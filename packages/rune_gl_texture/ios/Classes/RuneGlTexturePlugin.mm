#import "RuneGlTexturePlugin.h"

#import <UIKit/UIKit.h>

#include <atomic>
#include <cstdint>
#include <memory>
#include <string>

#include "RuneGlTextureIos.h"

// tvOS compiles this source by including it, and Clang checks the nullability
// annotations of an included file for completeness.
NS_ASSUME_NONNULL_BEGIN

namespace {

NSString* const kChannelName = @"rune_gl_texture";

bool LookupInt64(NSDictionary* _Nullable args, NSString* key, int64_t* out) {
  id value = args[key];
  if (![value isKindOfClass:[NSNumber class]]) {
    return false;
  }
  *out = [(NSNumber*)value longLongValue];
  return true;
}

std::string LookupStdString(NSDictionary* _Nullable args, NSString* key) {
  id value = args[key];
  if (![value isKindOfClass:[NSString class]]) {
    return std::string();
  }
  const char* utf8 = [(NSString*)value UTF8String];
  return utf8 != nullptr ? std::string(utf8) : std::string();
}

uint32_t ClampDim(int64_t value) {
  if (value < 2) {
    return 2u;
  }
  if (value > 8192) {
    return 8192u;
  }
  return static_cast<uint32_t>(value);
}

#ifdef RUNE_GL_TVOS_PROBES
// Scene identifiers the probe page passes to ask for the clear-only renderer.
// No scene of the Rust renderer has these names.
constexpr const char* kProbeClearScene = "__tvos_probe_clear__";
constexpr const char* kProbeClearNoReadbackScene =
    "__tvos_probe_clear_no_readback__";
#endif

}  // namespace

@interface RuneGlTextureHolder : NSObject <FlutterTexture> {
  std::shared_ptr<rune_gl::RuneGlTextureIos> _renderer;
  std::atomic<bool> _disposed;
}

@property(nonatomic, assign) int64_t textureId;
@property(nonatomic, weak) id<FlutterTextureRegistry> textureRegistry;

- (instancetype)initWithRenderer:
    (std::shared_ptr<rune_gl::RuneGlTextureIos>)renderer;
- (std::shared_ptr<rune_gl::RuneGlTextureIos>)renderer;
- (void)markDisposed;
- (void)notifyFrameAvailable;

@end

@implementation RuneGlTextureHolder

- (instancetype)initWithRenderer:
    (std::shared_ptr<rune_gl::RuneGlTextureIos>)renderer {
  self = [super init];
  if (self != nil) {
    _renderer = std::move(renderer);
    _disposed.store(false, std::memory_order_relaxed);
    _textureId = -1;
  }
  return self;
}

- (std::shared_ptr<rune_gl::RuneGlTextureIos>)renderer {
  return _renderer;
}

- (void)markDisposed {
  _disposed.store(true, std::memory_order_release);
}

- (void)notifyFrameAvailable {
  if (_disposed.load(std::memory_order_acquire)) {
    return;
  }
  __weak RuneGlTextureHolder* weakSelf = self;
  // FlutterTextureRegistry.textureFrameAvailable: must be called on the
  // platform (main) thread.
  dispatch_async(dispatch_get_main_queue(), ^{
    RuneGlTextureHolder* strongSelf = weakSelf;
    if (strongSelf == nil ||
        strongSelf->_disposed.load(std::memory_order_acquire)) {
      return;
    }
    id<FlutterTextureRegistry> registry = strongSelf.textureRegistry;
    const int64_t texId = strongSelf.textureId;
    if (registry != nil && texId >= 0) {
      [registry textureFrameAvailable:texId];
    }
  });
}

- (CVPixelBufferRef _Nullable)copyPixelBuffer {
  if (_disposed.load(std::memory_order_acquire) || _renderer == nullptr) {
    return nullptr;
  }
  return _renderer->CopyPixelBuffer();
}

- (void)onTextureUnregistered:(NSObject<FlutterTexture>*)texture {
  (void)texture;
  _disposed.store(true, std::memory_order_release);
#ifdef RUNE_GL_TVOS_PROBES
  NSLog(@"RUNE_PROBE GL onTextureUnregistered textureId=%lld", _textureId);
#endif
}

#ifdef RUNE_GL_TVOS_PROBES
- (void)dealloc {
  NSLog(@"RUNE_PROBE GL holder_dealloc textureId=%lld", _textureId);
}
#endif

@end

@interface RuneGlTexturePlugin ()

@property(nonatomic, strong) id<FlutterTextureRegistry> textureRegistry;
@property(nonatomic, strong)
    NSMutableDictionary<NSNumber*, RuneGlTextureHolder*>* textures;
@property(nonatomic, assign) BOOL suspended;

@end

@implementation RuneGlTexturePlugin

+ (void)registerWithRegistrar:(id<FlutterPluginRegistrar>)registrar {
  FlutterMethodChannel* channel =
      [FlutterMethodChannel methodChannelWithName:kChannelName
                                  binaryMessenger:[registrar messenger]];
  RuneGlTexturePlugin* instance =
      [[RuneGlTexturePlugin alloc] initWithTextureRegistry:[registrar textures]];
  [registrar addMethodCallDelegate:instance channel:channel];
#ifdef RUNE_GL_TVOS_PROBES
  // Declared by the tvOS forwarding source, the only one that defines the
  // macro.
  [RuneTvosProbe registerWithRegistrar:registrar];
#endif
}

- (instancetype)initWithTextureRegistry:
    (id<FlutterTextureRegistry>)textureRegistry {
  self = [super init];
  if (self != nil) {
    _textureRegistry = textureRegistry;
    _textures = [NSMutableDictionary dictionary];
    // Notifications are posted whether or not the app adopts UIScene, unlike
    // the application delegate callbacks.
    NSNotificationCenter* center = [NSNotificationCenter defaultCenter];
    [center addObserver:self
               selector:@selector(handleWillResignActive:)
                   name:UIApplicationWillResignActiveNotification
                 object:nil];
    [center addObserver:self
               selector:@selector(handleDidBecomeActive:)
                   name:UIApplicationDidBecomeActiveNotification
                 object:nil];
    [center addObserver:self
               selector:@selector(handleWillTerminate:)
                   name:UIApplicationWillTerminateNotification
                 object:nil];
  }
  return self;
}

// iOS terminates apps that submit GL commands in the background, so rendering
// stops before the app leaves the foreground and restarts when it returns.
- (void)handleWillResignActive:(NSNotification*)notification {
  (void)notification;
  self.suspended = YES;
  for (RuneGlTextureHolder* holder in [self.textures allValues]) {
    auto renderer = [holder renderer];
    if (renderer != nullptr) {
      renderer->Suspend();
    }
  }
}

- (void)handleDidBecomeActive:(NSNotification*)notification {
  (void)notification;
  self.suspended = NO;
  for (RuneGlTextureHolder* holder in [self.textures allValues]) {
    auto renderer = [holder renderer];
    if (renderer != nullptr) {
      renderer->Resume();
    }
  }
}

- (void)disposeAllTextures {
  NSArray<NSNumber*>* keys = [self.textures allKeys];
  for (NSNumber* key in keys) {
    RuneGlTextureHolder* holder = self.textures[key];
    if (holder == nil) {
      continue;
    }
    [holder markDisposed];
    auto renderer = [holder renderer];
    if (renderer != nullptr) {
      renderer->Dispose();
    }
    if (self.textureRegistry != nil && holder.textureId >= 0) {
      [self.textureRegistry unregisterTexture:holder.textureId];
    }
  }
  [self.textures removeAllObjects];
}

- (void)handleWillTerminate:(NSNotification*)notification {
  (void)notification;
  [self disposeAllTextures];
}

- (void)dealloc {
  [[NSNotificationCenter defaultCenter] removeObserver:self];
  [self disposeAllTextures];
}

- (void)handleMethodCall:(FlutterMethodCall*)call
                  result:(FlutterResult)result {
  NSString* method = call.method;
  NSDictionary* args =
      [call.arguments isKindOfClass:[NSDictionary class]] ? call.arguments : nil;

  if ([method isEqualToString:@"create"]) {
    [self handleCreateWithArgs:args result:result];
  } else if ([method isEqualToString:@"resize"]) {
    [self handleResizeWithArgs:args result:result];
  } else if ([method isEqualToString:@"setScene"]) {
    [self handleSetSceneWithArgs:args result:result];
  } else if ([method isEqualToString:@"markFrameAvailable"]) {
    [self handleMarkFrameAvailableWithArgs:args result:result];
  } else if ([method isEqualToString:@"startWarmup"]) {
    [self handleStartWarmupWithArgs:args result:result];
  } else if ([method isEqualToString:@"getWarmupProgress"]) {
    [self handleGetWarmupProgressWithArgs:args result:result];
  } else if ([method isEqualToString:@"dispose"]) {
    [self handleDisposeWithArgs:args result:result];
  } else {
    result(FlutterMethodNotImplemented);
  }
}

- (void)handleCreateWithArgs:(NSDictionary* _Nullable)args
                      result:(FlutterResult)result {
  if (args == nil) {
    result([FlutterError errorWithCode:@"INVALID_ARGS"
                               message:@"create requires an argument map"
                               details:nil]);
    return;
  }

  int64_t width = 2;
  int64_t height = 2;
  LookupInt64(args, @"width", &width);
  LookupInt64(args, @"height", &height);

  rune_gl::CreateOptions opts;
  opts.width = ClampDim(width);
  opts.height = ClampDim(height);
  opts.shader_dir = LookupStdString(args, @"shaderDir");
  opts.asset_dir = LookupStdString(args, @"assetDir");
  opts.cache_dir = LookupStdString(args, @"cacheDir");
  opts.scene_id = LookupStdString(args, @"sceneId");
#ifdef RUNE_GL_TVOS_PROBES
  if (opts.scene_id == kProbeClearScene ||
      opts.scene_id == kProbeClearNoReadbackScene) {
    opts.probe_clear_only = true;
    opts.probe_forbid_readback = opts.scene_id == kProbeClearNoReadbackScene;
  }
#endif

  rune_gl::CreateError err;
  auto renderer = rune_gl::RuneGlTextureIos::Create(opts, &err);
  if (renderer == nullptr) {
    NSString* code =
        err.code.empty() ? @"CREATE_FAILED"
                         : [NSString stringWithUTF8String:err.code.c_str()];
    NSString* message =
        err.message.empty()
            ? @"Failed to create RuneGlTexture"
            : [NSString stringWithUTF8String:err.message.c_str()];
    result([FlutterError errorWithCode:code message:message details:nil]);
    return;
  }

  RuneGlTextureHolder* holder =
      [[RuneGlTextureHolder alloc] initWithRenderer:renderer];
  holder.textureRegistry = self.textureRegistry;

  const int64_t textureId = [self.textureRegistry registerTexture:holder];
  if (textureId < 0) {
    [holder markDisposed];
    renderer->Dispose();
    result([FlutterError errorWithCode:@"REGISTER_FAILED"
                               message:@"Failed to register FlutterTexture"
                               details:nil]);
    return;
  }

  holder.textureId = textureId;
#ifdef RUNE_GL_TVOS_PROBES
  NSLog(@"RUNE_PROBE GL registered textureId=%lld scene='%s'", textureId,
        opts.scene_id.c_str());
#endif
  __weak RuneGlTextureHolder* weakHolder = holder;
  renderer->SetFrameAvailableCallback([weakHolder]() {
    RuneGlTextureHolder* strongHolder = weakHolder;
    if (strongHolder != nil) {
      [strongHolder notifyFrameAvailable];
    }
  });

  self.textures[@(textureId)] = holder;
  if (self.suspended) {
    renderer->Suspend();
  }
  // Trigger an initial frame immediately so the first CVPixelBuffer is ready.
  renderer->RequestFrame();

  result(@(textureId));
}

- (void)handleResizeWithArgs:(NSDictionary* _Nullable)args
                      result:(FlutterResult)result {
  int64_t textureId = -1;
  int64_t width = 2;
  int64_t height = 2;
  if (args == nil || !LookupInt64(args, @"textureId", &textureId) ||
      !LookupInt64(args, @"width", &width) ||
      !LookupInt64(args, @"height", &height)) {
    result([FlutterError
        errorWithCode:@"INVALID_ARGS"
              message:@"resize requires textureId, width, height"
              details:nil]);
    return;
  }

  RuneGlTextureHolder* holder = self.textures[@(textureId)];
  if (holder == nil) {
    result([FlutterError errorWithCode:@"NOT_FOUND"
                               message:@"Unknown textureId"
                               details:nil]);
    return;
  }

  auto renderer = [holder renderer];
  if (renderer != nullptr) {
    renderer->Resize(ClampDim(width), ClampDim(height));
  }
  result(nil);
}

- (void)handleSetSceneWithArgs:(NSDictionary* _Nullable)args
                        result:(FlutterResult)result {
  int64_t textureId = -1;
  if (args == nil || !LookupInt64(args, @"textureId", &textureId)) {
    result([FlutterError
        errorWithCode:@"INVALID_ARGS"
              message:@"setScene requires textureId and sceneId"
              details:nil]);
    return;
  }
  const std::string sceneId = LookupStdString(args, @"sceneId");
  if (sceneId.empty()) {
    result([FlutterError
        errorWithCode:@"INVALID_ARGS"
              message:@"setScene requires textureId and sceneId"
              details:nil]);
    return;
  }

  RuneGlTextureHolder* holder = self.textures[@(textureId)];
  if (holder == nil) {
    result([FlutterError errorWithCode:@"NOT_FOUND"
                               message:@"Unknown textureId"
                               details:nil]);
    return;
  }

  auto renderer = [holder renderer];
  std::string err;
  if (renderer == nullptr || !renderer->SetScene(sceneId, &err)) {
    NSString* message =
        err.empty() ? @"Failed to set scene"
                    : [NSString stringWithUTF8String:err.c_str()];
    result([FlutterError errorWithCode:@"SET_SCENE_FAILED"
                               message:message
                               details:nil]);
    return;
  }
  result(nil);
}

- (void)handleMarkFrameAvailableWithArgs:(NSDictionary* _Nullable)args
                                  result:(FlutterResult)result {
  int64_t textureId = -1;
  if (args == nil || !LookupInt64(args, @"textureId", &textureId)) {
    result([FlutterError errorWithCode:@"INVALID_ARGS"
                               message:@"markFrameAvailable requires textureId"
                               details:nil]);
    return;
  }

  RuneGlTextureHolder* holder = self.textures[@(textureId)];
  if (holder != nil) {
    auto renderer = [holder renderer];
    if (renderer != nullptr) {
      renderer->RequestFrame();
    }
  }
  result(nil);
}

- (NSDictionary*)encodeWarmupProgress:(const rune_gl::WarmupProgress&)p
                               active:(bool)active {
  return @{
    @"active" : @(active),
    @"completedSteps" : @(p.completed_steps),
    @"totalSteps" : @(p.total_steps),
    @"progress" : @(static_cast<double>(p.progress)),
    @"etaSeconds" : @(static_cast<double>(p.eta_seconds)),
    @"currentSceneId" : @(p.current_scene_id),
    @"isComplete" : @(p.is_complete != 0),
  };
}

- (void)handleStartWarmupWithArgs:(NSDictionary* _Nullable)args
                           result:(FlutterResult)result {
  int64_t textureId = -1;
  int64_t tier = 2;
  if (args == nil || !LookupInt64(args, @"textureId", &textureId)) {
    result([FlutterError errorWithCode:@"INVALID_ARGS"
                               message:@"startWarmup requires textureId"
                               details:nil]);
    return;
  }
  LookupInt64(args, @"tier", &tier);
  if (tier < 0 || tier > 3) {
    result([FlutterError errorWithCode:@"INVALID_ARGS"
                               message:@"startWarmup tier must be in 0..=3"
                               details:nil]);
    return;
  }

  RuneGlTextureHolder* holder = self.textures[@(textureId)];
  if (holder == nil) {
    result([FlutterError errorWithCode:@"NOT_FOUND"
                               message:@"Unknown textureId"
                               details:nil]);
    return;
  }

  auto renderer = [holder renderer];
  rune_gl::WarmupProgress progress{};
  bool active = false;
  std::string err;
  if (renderer == nullptr ||
      !renderer->StartWarmup(static_cast<uint32_t>(tier), &progress, &active,
                             &err)) {
    NSString* message =
        err.empty() ? @"Failed to start warmup"
                    : [NSString stringWithUTF8String:err.c_str()];
    result([FlutterError errorWithCode:@"WARMUP_FAILED"
                               message:message
                               details:nil]);
    return;
  }
  result([self encodeWarmupProgress:progress active:active]);
}

- (void)handleGetWarmupProgressWithArgs:(NSDictionary* _Nullable)args
                                 result:(FlutterResult)result {
  int64_t textureId = -1;
  if (args == nil || !LookupInt64(args, @"textureId", &textureId)) {
    result([FlutterError errorWithCode:@"INVALID_ARGS"
                               message:@"getWarmupProgress requires textureId"
                               details:nil]);
    return;
  }

  RuneGlTextureHolder* holder = self.textures[@(textureId)];
  if (holder == nil) {
    result(nil);
    return;
  }

  auto renderer = [holder renderer];
  rune_gl::WarmupProgress progress{};
  bool active = false;
  if (renderer == nullptr || !renderer->GetWarmupProgress(&progress, &active)) {
    result(nil);
    return;
  }
  result([self encodeWarmupProgress:progress active:active]);
}

- (void)handleDisposeWithArgs:(NSDictionary* _Nullable)args
                       result:(FlutterResult)result {
  int64_t textureId = -1;
  if (args == nil || !LookupInt64(args, @"textureId", &textureId)) {
    result([FlutterError errorWithCode:@"INVALID_ARGS"
                               message:@"dispose requires textureId"
                               details:nil]);
    return;
  }

  NSNumber* key = @(textureId);
  RuneGlTextureHolder* holder = self.textures[key];
  if (holder != nil) {
    [self.textures removeObjectForKey:key];
    [holder markDisposed];
    auto renderer = [holder renderer];
    if (renderer != nullptr) {
      renderer->Dispose();
    }
    if (self.textureRegistry != nil) {
      [self.textureRegistry unregisterTexture:textureId];
#ifdef RUNE_GL_TVOS_PROBES
      NSLog(@"RUNE_PROBE GL unregisterTexture textureId=%lld", textureId);
#endif
    }
  }
  result(nil);
}

@end

NS_ASSUME_NONNULL_END
