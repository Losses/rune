#import "RuneTvosProbe.h"

#ifdef RUNE_GL_TVOS_PROBES

#import <CoreVideo/CoreVideo.h>
#import <UIKit/UIKit.h>

#include <dlfcn.h>

#include <atomic>
#include <cstdint>
#include <cstring>
#include <mutex>

namespace {

NSString* const kProbeChannelName = @"rune_gl_texture/tvos_probe";

constexpr double kFramesPerSecond = 60.0;
// 97 frames are 1.617 s, so two screenshots a whole number of seconds apart
// never show the bar in the same place.
constexpr uint64_t kBarPeriodFrames = 97;
constexpr int kFrameNumberBits = 24;

std::atomic<int64_t> g_next_instance{0};
std::atomic<int64_t> g_live_instances{0};
std::atomic<int64_t> g_live_timers{0};
std::atomic<int64_t> g_live_buffers{0};

// Mirrors `RuneTvosProbeInputs` in native/hub/src/tvos_visualizer_probe.rs.
struct ProbeInputs {
  uint64_t snapshot_generation;
  uint64_t covers_generation;
  uint64_t library_generation;
  uint64_t playing_generation;
  uint8_t library_atlas_decoded;
  uint8_t playing_cover_decoded;
};

using PublishInputsFn =
    int32_t (*)(const char*, uint32_t, uint32_t, uint32_t, ProbeInputs*);
using ClearInputsFn = void (*)();

// The order RuneGlTextureIos::LoadHubSymbols tries after the process-wide
// lookup.
constexpr const char* kHubCandidatePaths[] = {
    "@rpath/hub.framework/hub",
    "@rpath/libhub.framework/libhub",
    "@rpath/rinf.framework/rinf",
    "@executable_path/Frameworks/hub.framework/hub",
    "@executable_path/Frameworks/rinf.framework/rinf",
};

constexpr const char* kHubSymbols[] = {
    "rune_gl_create",
    "rune_gl_destroy",
    "rune_gl_render",
    "rune_gl_render_to_fbo",
    "rune_gl_render_to_surface",
    "rune_gl_set_scene",
    "rune_gl_warmup_begin",
    "rune_gl_warmup_get_progress",
    "rune_gl_warmup_step",
};

void* ResolveHubSymbol(const char* name) {
  void* symbol = dlsym(RTLD_DEFAULT, name);
  if (symbol != nullptr) {
    return symbol;
  }
  for (const char* path : kHubCandidatePaths) {
    void* handle = dlopen(path, RTLD_LAZY | RTLD_NOLOAD);
    if (handle == nullptr) {
      continue;
    }
    symbol = dlsym(handle, name);
    dlclose(handle);
    if (symbol != nullptr) {
      return symbol;
    }
  }
  return nullptr;
}

const char* ImageOf(void* symbol) {
  Dl_info info{};
  if (symbol == nullptr || dladdr(symbol, &info) == 0 ||
      info.dli_fname == nullptr) {
    return "(none)";
  }
  return info.dli_fname;
}

// Reports where each of the nine renderer entry points resolves, first by the
// process-wide lookup and then through each framework handle. Nothing is
// opened before the process-wide pass, so that pass shows what is visible at
// plugin load on its own.
void LogHubSymbolLookup() {
  int default_found = 0;
  for (const char* name : kHubSymbols) {
    dlerror();
    void* symbol = dlsym(RTLD_DEFAULT, name);
    const char* error = symbol == nullptr ? dlerror() : nullptr;
    if (symbol != nullptr) {
      ++default_found;
    }
    NSLog(@"RUNE_PROBE P4b lookup=RTLD_DEFAULT symbol=%s address=%p "
          @"image=%s dlerror=%s",
          name, symbol, ImageOf(symbol), error != nullptr ? error : "(none)");
  }
  NSLog(@"RUNE_PROBE P4b lookup=RTLD_DEFAULT found=%d of %zu", default_found,
        sizeof(kHubSymbols) / sizeof(kHubSymbols[0]));

  for (const char* path : kHubCandidatePaths) {
    dlerror();
    void* handle = dlopen(path, RTLD_LAZY | RTLD_NOLOAD);
    const bool already_loaded = handle != nullptr;
    if (handle == nullptr) {
      handle = dlopen(path, RTLD_LAZY);
    }
    if (handle == nullptr) {
      const char* error = dlerror();
      NSLog(@"RUNE_PROBE P4b lookup=handle path=%s dlopen failed dlerror=%s",
            path, error != nullptr ? error : "(none)");
      continue;
    }
    int found = 0;
    for (const char* name : kHubSymbols) {
      dlerror();
      void* symbol = dlsym(handle, name);
      const char* error = symbol == nullptr ? dlerror() : nullptr;
      if (symbol != nullptr) {
        ++found;
      }
      NSLog(@"RUNE_PROBE P4b lookup=handle path=%s symbol=%s address=%p "
            @"image=%s dlerror=%s",
            path, name, symbol, ImageOf(symbol),
            error != nullptr ? error : "(none)");
    }
    NSLog(@"RUNE_PROBE P4b lookup=handle path=%s already_loaded=%d found=%d "
          @"of %zu",
          path, already_loaded ? 1 : 0, found,
          sizeof(kHubSymbols) / sizeof(kHubSymbols[0]));
    dlclose(handle);
  }
}

bool LookupInt64(NSDictionary* args, NSString* key, int64_t* out) {
  id value = args[key];
  if (![value isKindOfClass:[NSNumber class]]) {
    return false;
  }
  *out = [(NSNumber*)value longLongValue];
  return true;
}

size_t ClampSide(int64_t value) {
  if (value < 64) {
    return 64;
  }
  if (value > 4096) {
    return 4096;
  }
  return static_cast<size_t>(value);
}

struct Bgra {
  uint8_t b;
  uint8_t g;
  uint8_t r;
};

void FillRect(uint8_t* base,
              size_t bytes_per_row,
              size_t x0,
              size_t y0,
              size_t x1,
              size_t y1,
              Bgra colour) {
  for (size_t y = y0; y < y1; ++y) {
    uint8_t* row = base + y * bytes_per_row;
    for (size_t x = x0; x < x1; ++x) {
      uint8_t* px = row + x * 4;
      px[0] = colour.b;
      px[1] = colour.g;
      px[2] = colour.r;
      px[3] = 255;
    }
  }
}

// Draws the test pattern for `frame`:
//   corners      red top left, green top right, blue bottom left, white
//                bottom right, each a quarter of the side;
//   cell ruler   24 cells alternating magenta and cyan, magenta first;
//   frame strip  the low 24 bits of `frame`, most significant cell first,
//                white for 1 and black for 0, under the ruler;
//   bar          a yellow block crossing the width every 97 frames.
void DrawPattern(uint8_t* base,
                 size_t bytes_per_row,
                 size_t width,
                 size_t height,
                 uint64_t frame) {
  FillRect(base, bytes_per_row, 0, 0, width, height, Bgra{48, 48, 48});

  const size_t corner_w = width / 4;
  const size_t corner_h = height / 4;
  FillRect(base, bytes_per_row, 0, 0, corner_w, corner_h, Bgra{0, 0, 255});
  FillRect(base, bytes_per_row, width - corner_w, 0, width, corner_h,
           Bgra{0, 255, 0});
  FillRect(base, bytes_per_row, 0, height - corner_h, corner_w, height,
           Bgra{255, 0, 0});
  FillRect(base, bytes_per_row, width - corner_w, height - corner_h, width,
           height, Bgra{255, 255, 255});

  const size_t strip_x0 = width / 8;
  const size_t strip_w = (width * 3) / 4;
  const size_t ruler_y0 = (height * 5) / 16;
  const size_t strip_y0 = (height * 6) / 16;
  const size_t strip_y1 = (height * 8) / 16;
  for (int cell = 0; cell < kFrameNumberBits; ++cell) {
    const size_t x0 = strip_x0 + (strip_w * cell) / kFrameNumberBits;
    const size_t x1 = strip_x0 + (strip_w * (cell + 1)) / kFrameNumberBits;
    FillRect(base, bytes_per_row, x0, ruler_y0, x1, strip_y0,
             (cell % 2) == 0 ? Bgra{255, 0, 255} : Bgra{255, 255, 0});
    const bool bit = ((frame >> (kFrameNumberBits - 1 - cell)) & 1u) != 0;
    FillRect(base, bytes_per_row, x0, strip_y0, x1, strip_y1,
             bit ? Bgra{255, 255, 255} : Bgra{0, 0, 0});
  }

  const size_t bar_w = width / 16;
  const size_t bar_x0 =
      ((frame % kBarPeriodFrames) * (width - bar_w)) / (kBarPeriodFrames - 1);
  FillRect(base, bytes_per_row, bar_x0, (height * 9) / 16, bar_x0 + bar_w,
           (height * 11) / 16, Bgra{0, 255, 255});
}

}  // namespace

// Attached to every pixel buffer the debug texture hands out. CoreVideo
// releases a buffer's attachments when it frees the buffer, so the count of
// live tokens is the count of buffers somebody still holds.
@interface RuneTvosProbeBufferToken : NSObject
@end

@implementation RuneTvosProbeBufferToken

- (instancetype)init {
  self = [super init];
  if (self != nil) {
    g_live_buffers.fetch_add(1);
  }
  return self;
}

- (void)dealloc {
  g_live_buffers.fetch_sub(1);
}

@end

// A CPU-drawn external texture that needs neither OpenGL nor the Rust hub.
// Every frame is a new buffer, so one Flutter may still be sampling is never
// written again.
@interface RuneTvosProbeTexture : NSObject <FlutterTexture> {
  std::mutex _mutex;
  CVPixelBufferRef _latest;
  uint64_t _latestFrame;
  uint64_t _produced;
  uint64_t _notified;
  uint64_t _copied;
  size_t _width;
  size_t _height;
  bool _stopped;
  bool _formatLogged;
}

@property(nonatomic, assign) int64_t instanceId;
@property(nonatomic, assign) int64_t textureId;
@property(nonatomic, weak) id<FlutterTextureRegistry> textureRegistry;
@property(nonatomic, strong) dispatch_queue_t queue;
@property(nonatomic, strong, nullable) dispatch_source_t timer;

@end

@implementation RuneTvosProbeTexture

- (instancetype)initWithWidth:(size_t)width height:(size_t)height {
  self = [super init];
  if (self != nil) {
    _latest = nullptr;
    _latestFrame = 0;
    _produced = 0;
    _notified = 0;
    _copied = 0;
    _width = width;
    _height = height;
    _stopped = false;
    _formatLogged = false;
    _textureId = -1;
    _instanceId = g_next_instance.fetch_add(1) + 1;
    _queue = dispatch_queue_create("ci.not.rune.tvos_probe_texture",
                                   DISPATCH_QUEUE_SERIAL);
    const int64_t live = g_live_instances.fetch_add(1) + 1;
    NSLog(@"RUNE_PROBE P1 init inst=%lld %zux%zu live_instances=%lld",
          _instanceId, width, height, live);
  }
  return self;
}

- (void)dealloc {
  if (_latest != nullptr) {
    CVPixelBufferRelease(_latest);
  }
  const int64_t live = g_live_instances.fetch_sub(1) - 1;
  NSLog(@"RUNE_PROBE P1 dealloc inst=%lld live_instances=%lld "
        @"live_timers=%lld live_buffers=%lld",
        _instanceId, live, g_live_timers.load(), g_live_buffers.load());
}

- (void)start {
  dispatch_source_t timer =
      dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, self.queue);
  const uint64_t interval =
      static_cast<uint64_t>(NSEC_PER_SEC / kFramesPerSecond);
  dispatch_source_set_timer(timer, dispatch_time(DISPATCH_TIME_NOW, 0),
                            interval, interval / 10);
  __weak RuneTvosProbeTexture* weakSelf = self;
  dispatch_source_set_event_handler(timer, ^{
    [weakSelf produceFrame];
  });
  const int64_t instance = self.instanceId;
  dispatch_source_set_cancel_handler(timer, ^{
    const int64_t live = g_live_timers.fetch_sub(1) - 1;
    NSLog(@"RUNE_PROBE P1 timer_cancelled inst=%lld live_timers=%lld",
          instance, live);
  });
  g_live_timers.fetch_add(1);
  self.timer = timer;
  dispatch_resume(timer);
}

- (void)resizeToWidth:(size_t)width height:(size_t)height {
  std::lock_guard<std::mutex> lock(_mutex);
  _width = width;
  _height = height;
  _formatLogged = false;
  NSLog(@"RUNE_PROBE P1 resize inst=%lld %zux%zu after_frame=%llu",
        self.instanceId, width, height,
        static_cast<unsigned long long>(_produced));
}

// Returns a buffer the caller releases, or null when none could be made.
- (CVPixelBufferRef)makeBufferWithWidth:(size_t)width
                                 height:(size_t)height
                                  frame:(uint64_t)frame
                              logFormat:(bool)logFormat {
  NSDictionary* attributes = @{
    (__bridge NSString*)kCVPixelBufferIOSurfacePropertiesKey : @{},
    (__bridge NSString*)kCVPixelBufferMetalCompatibilityKey : @YES,
  };
  CVPixelBufferRef buffer = nullptr;
  const CVReturn created = CVPixelBufferCreate(
      kCFAllocatorDefault, width, height, kCVPixelFormatType_32BGRA,
      (__bridge CFDictionaryRef)attributes, &buffer);
  if (created != kCVReturnSuccess || buffer == nullptr) {
    NSLog(@"RUNE_PROBE P1 buffer_failed inst=%lld CVPixelBufferCreate "
          @"CVReturn=%d",
          self.instanceId, static_cast<int>(created));
    return nullptr;
  }
  CVBufferSetAttachment(buffer, CFSTR("RuneTvosProbeBufferToken"),
                        (__bridge CFTypeRef)[[RuneTvosProbeBufferToken alloc]
                            init],
                        kCVAttachmentMode_ShouldNotPropagate);

  const CVReturn locked = CVPixelBufferLockBaseAddress(buffer, 0);
  if (locked != kCVReturnSuccess) {
    NSLog(@"RUNE_PROBE P1 buffer_failed inst=%lld "
          @"CVPixelBufferLockBaseAddress CVReturn=%d",
          self.instanceId, static_cast<int>(locked));
    CVPixelBufferRelease(buffer);
    return nullptr;
  }
  uint8_t* base = static_cast<uint8_t*>(CVPixelBufferGetBaseAddress(buffer));
  const size_t bytes_per_row = CVPixelBufferGetBytesPerRow(buffer);
  if (base == nullptr || bytes_per_row < width * 4) {
    CVPixelBufferUnlockBaseAddress(buffer, 0);
    CVPixelBufferRelease(buffer);
    return nullptr;
  }
  DrawPattern(base, bytes_per_row, width, height, frame);
  CVPixelBufferUnlockBaseAddress(buffer, 0);

  if (logFormat) {
    const OSType format = CVPixelBufferGetPixelFormatType(buffer);
    NSLog(@"RUNE_PROBE P1 format inst=%lld fourcc=%c%c%c%c %zux%zu "
          @"bytesPerRow=%zu width_x4=%zu row_padding=%zu iosurface=%d "
          @"frame=%llu",
          self.instanceId, static_cast<char>((format >> 24) & 0xFF),
          static_cast<char>((format >> 16) & 0xFF),
          static_cast<char>((format >> 8) & 0xFF),
          static_cast<char>(format & 0xFF), width, height, bytes_per_row,
          width * 4, bytes_per_row - width * 4,
          CVPixelBufferGetIOSurface(buffer) != nullptr ? 1 : 0,
          static_cast<unsigned long long>(frame));
  }
  return buffer;
}

- (void)produceFrame {
  size_t width = 0;
  size_t height = 0;
  uint64_t frame = 0;
  bool log_format = false;
  {
    std::lock_guard<std::mutex> lock(_mutex);
    if (_stopped) {
      return;
    }
    width = _width;
    height = _height;
    frame = _produced + 1;
    log_format = !_formatLogged;
  }

  CVPixelBufferRef buffer = [self makeBufferWithWidth:width
                                               height:height
                                                frame:frame
                                            logFormat:log_format];
  if (buffer == nullptr) {
    return;
  }

  CVPixelBufferRef previous = nullptr;
  {
    std::lock_guard<std::mutex> lock(_mutex);
    if (_stopped) {
      previous = buffer;
    } else {
      previous = _latest;
      _latest = buffer;
      _latestFrame = frame;
      _produced = frame;
      _formatLogged = true;
    }
  }
  if (previous != nullptr) {
    CVPixelBufferRelease(previous);
  }

  __weak RuneTvosProbeTexture* weakSelf = self;
  // FlutterTextureRegistry is used on the platform thread only.
  dispatch_async(dispatch_get_main_queue(), ^{
    [weakSelf notifyFrame:frame];
  });
}

- (void)notifyFrame:(uint64_t)frame {
  uint64_t notified = 0;
  {
    std::lock_guard<std::mutex> lock(_mutex);
    if (_stopped) {
      return;
    }
    notified = ++_notified;
  }
  id<FlutterTextureRegistry> registry = self.textureRegistry;
  if (registry == nil || self.textureId < 0) {
    return;
  }
  [registry textureFrameAvailable:self.textureId];
  if ((notified % 60) == 1) {
    NSLog(@"RUNE_PROBE P1 notify inst=%lld notify=%llu frame=%llu "
          @"live_buffers=%lld",
          self.instanceId, static_cast<unsigned long long>(notified),
          static_cast<unsigned long long>(frame), g_live_buffers.load());
  }
}

- (void)stop {
  CVPixelBufferRef latest = nullptr;
  uint64_t produced = 0;
  uint64_t notified = 0;
  uint64_t copied = 0;
  {
    std::lock_guard<std::mutex> lock(_mutex);
    if (_stopped) {
      return;
    }
    _stopped = true;
    latest = _latest;
    _latest = nullptr;
    produced = _produced;
    notified = _notified;
    copied = _copied;
  }
  if (latest != nullptr) {
    CVPixelBufferRelease(latest);
  }
  if (self.timer != nil) {
    dispatch_source_cancel(self.timer);
    self.timer = nil;
  }
  NSLog(@"RUNE_PROBE P1 stop inst=%lld produced=%llu notified=%llu "
        @"copied=%llu",
        self.instanceId, static_cast<unsigned long long>(produced),
        static_cast<unsigned long long>(notified),
        static_cast<unsigned long long>(copied));
}

- (CVPixelBufferRef _Nullable)copyPixelBuffer {
  CVPixelBufferRef buffer = nullptr;
  uint64_t copied = 0;
  uint64_t frame = 0;
  uint64_t notified = 0;
  bool stopped = false;
  {
    std::lock_guard<std::mutex> lock(_mutex);
    stopped = _stopped;
    if (!_stopped && _latest != nullptr) {
      buffer = CVPixelBufferRetain(_latest);
      copied = ++_copied;
      frame = _latestFrame;
      notified = _notified;
    }
  }
  if (stopped) {
    NSLog(@"RUNE_PROBE P1 copy_after_stop inst=%lld", self.instanceId);
    return nullptr;
  }
  if (buffer != nullptr) {
    NSLog(@"RUNE_PROBE P1 copy inst=%lld copy=%llu frame=%llu notify=%llu",
          self.instanceId, static_cast<unsigned long long>(copied),
          static_cast<unsigned long long>(frame),
          static_cast<unsigned long long>(notified));
  }
  return buffer;
}

- (void)onTextureUnregistered:(NSObject<FlutterTexture>*)texture {
  (void)texture;
  NSLog(@"RUNE_PROBE P1 onTextureUnregistered inst=%lld", self.instanceId);
}

@end

@interface RuneTvosProbe ()

@property(nonatomic, strong) id<FlutterTextureRegistry> textureRegistry;
@property(nonatomic, strong)
    NSMutableDictionary<NSNumber*, RuneTvosProbeTexture*>* textures;

@end

@implementation RuneTvosProbe

+ (void)registerWithRegistrar:(id<FlutterPluginRegistrar>)registrar {
  LogHubSymbolLookup();

  FlutterMethodChannel* channel =
      [FlutterMethodChannel methodChannelWithName:kProbeChannelName
                                  binaryMessenger:[registrar messenger]];
  RuneTvosProbe* instance = [[RuneTvosProbe alloc] init];
  instance.textureRegistry = [registrar textures];
  instance.textures = [NSMutableDictionary dictionary];
  // The messenger keeps the handler, and the handler keeps the probe object,
  // for as long as the engine runs.
  [channel setMethodCallHandler:^(FlutterMethodCall* call,
                                  FlutterResult result) {
    [instance handleMethodCall:call result:result];
  }];
  NSNotificationCenter* center = [NSNotificationCenter defaultCenter];
  [center addObserverForName:UIApplicationWillResignActiveNotification
                      object:nil
                       queue:nil
                  usingBlock:^(NSNotification* notification) {
                    (void)notification;
                    NSLog(@"RUNE_PROBE app willResignActive");
                  }];
  [center addObserverForName:UIApplicationDidBecomeActiveNotification
                      object:nil
                       queue:nil
                  usingBlock:^(NSNotification* notification) {
                    (void)notification;
                    NSLog(@"RUNE_PROBE app didBecomeActive");
                  }];
  NSLog(@"RUNE_PROBE registered channel=%@", kProbeChannelName);
}

- (void)handleMethodCall:(FlutterMethodCall*)call result:(FlutterResult)result {
  NSString* method = call.method;
  NSDictionary* args =
      [call.arguments isKindOfClass:[NSDictionary class]] ? call.arguments : nil;

  if ([method isEqualToString:@"createDebugTexture"]) {
    [self createDebugTextureWithArgs:args result:result];
  } else if ([method isEqualToString:@"resizeDebugTexture"]) {
    [self resizeDebugTextureWithArgs:args result:result];
  } else if ([method isEqualToString:@"disposeDebugTexture"]) {
    [self disposeDebugTextureWithArgs:args result:result];
  } else if ([method isEqualToString:@"counts"]) {
    result(@{
      @"instances" : @(g_live_instances.load()),
      @"timers" : @(g_live_timers.load()),
      @"buffers" : @(g_live_buffers.load()),
    });
  } else if ([method isEqualToString:@"publishInputs"]) {
    [self publishInputsWithArgs:args result:result];
  } else if ([method isEqualToString:@"clearInputs"]) {
    [self clearInputsWithResult:result];
  } else if ([method isEqualToString:@"mark"]) {
    id text = args[@"text"];
    NSLog(@"RUNE_PROBE mark %@ live_instances=%lld live_timers=%lld "
          @"live_buffers=%lld",
          [text isKindOfClass:[NSString class]] ? text : @"(none)",
          g_live_instances.load(), g_live_timers.load(),
          g_live_buffers.load());
    result(nil);
  } else {
    result(FlutterMethodNotImplemented);
  }
}

- (void)createDebugTextureWithArgs:(NSDictionary* _Nullable)args
                            result:(FlutterResult)result {
  int64_t width = 0;
  int64_t height = 0;
  if (args == nil || !LookupInt64(args, @"width", &width) ||
      !LookupInt64(args, @"height", &height)) {
    result([FlutterError
        errorWithCode:@"INVALID_ARGS"
              message:@"createDebugTexture requires width and height"
              details:nil]);
    return;
  }
  RuneTvosProbeTexture* texture =
      [[RuneTvosProbeTexture alloc] initWithWidth:ClampSide(width)
                                           height:ClampSide(height)];
  texture.textureRegistry = self.textureRegistry;
  const int64_t textureId = [self.textureRegistry registerTexture:texture];
  if (textureId < 0) {
    result([FlutterError errorWithCode:@"REGISTER_FAILED"
                               message:@"Failed to register FlutterTexture"
                               details:nil]);
    return;
  }
  texture.textureId = textureId;
  self.textures[@(textureId)] = texture;
  NSLog(@"RUNE_PROBE P1 registered inst=%lld textureId=%lld",
        texture.instanceId, textureId);
  [texture start];
  result(@(textureId));
}

- (void)resizeDebugTextureWithArgs:(NSDictionary* _Nullable)args
                            result:(FlutterResult)result {
  int64_t textureId = -1;
  int64_t width = 0;
  int64_t height = 0;
  if (args == nil || !LookupInt64(args, @"textureId", &textureId) ||
      !LookupInt64(args, @"width", &width) ||
      !LookupInt64(args, @"height", &height)) {
    result([FlutterError
        errorWithCode:@"INVALID_ARGS"
              message:@"resizeDebugTexture requires textureId, width, height"
              details:nil]);
    return;
  }
  RuneTvosProbeTexture* texture = self.textures[@(textureId)];
  if (texture == nil) {
    result([FlutterError errorWithCode:@"NOT_FOUND"
                               message:@"Unknown textureId"
                               details:nil]);
    return;
  }
  [texture resizeToWidth:ClampSide(width) height:ClampSide(height)];
  result(nil);
}

- (void)disposeDebugTextureWithArgs:(NSDictionary* _Nullable)args
                             result:(FlutterResult)result {
  int64_t textureId = -1;
  if (args == nil || !LookupInt64(args, @"textureId", &textureId)) {
    result([FlutterError
        errorWithCode:@"INVALID_ARGS"
              message:@"disposeDebugTexture requires textureId"
              details:nil]);
    return;
  }
  NSNumber* key = @(textureId);
  RuneTvosProbeTexture* texture = self.textures[key];
  if (texture != nil) {
    [self.textures removeObjectForKey:key];
    // Production stops and queued notifications turn into no-ops before the
    // registry lets go of the texture.
    [texture stop];
    [self.textureRegistry unregisterTexture:textureId];
    NSLog(@"RUNE_PROBE P1 unregisterTexture inst=%lld textureId=%lld",
          texture.instanceId, textureId);
  }
  result(nil);
}

- (void)publishInputsWithArgs:(NSDictionary* _Nullable)args
                       result:(FlutterResult)result {
  int64_t tier = 0;
  int64_t variant = 0;
  int64_t frameIndex = 0;
  id scene = args[@"sceneId"];
  if (args == nil || ![scene isKindOfClass:[NSString class]] ||
      !LookupInt64(args, @"tier", &tier) ||
      !LookupInt64(args, @"variant", &variant) ||
      !LookupInt64(args, @"frameIndex", &frameIndex) || tier < 0 ||
      variant < 0 || frameIndex < 0) {
    result([FlutterError
        errorWithCode:@"INVALID_ARGS"
              message:@"publishInputs requires sceneId, tier, variant, "
                      @"frameIndex"
              details:nil]);
    return;
  }
  static PublishInputsFn publish = reinterpret_cast<PublishInputsFn>(
      ResolveHubSymbol("rune_tvos_probe_publish_inputs"));
  if (publish == nullptr) {
    result([FlutterError
        errorWithCode:@"HUB_SYMBOL_MISSING"
              message:@"rune_tvos_probe_publish_inputs was not found"
              details:nil]);
    return;
  }
  ProbeInputs inputs{};
  const int32_t status =
      publish([(NSString*)scene UTF8String], static_cast<uint32_t>(tier),
              static_cast<uint32_t>(variant),
              static_cast<uint32_t>(frameIndex), &inputs);
  if (status != 0 || (frameIndex % 60) == 0) {
    NSLog(@"RUNE_PROBE P3 inputs scene=%@ tier=%lld variant=%lld "
          @"frame_index=%lld status=%d snapshot_generation=%llu "
          @"covers_generation=%llu library_generation=%llu "
          @"playing_generation=%llu atlas_decoded=%d playing_decoded=%d",
          scene, tier, variant, frameIndex, status,
          static_cast<unsigned long long>(inputs.snapshot_generation),
          static_cast<unsigned long long>(inputs.covers_generation),
          static_cast<unsigned long long>(inputs.library_generation),
          static_cast<unsigned long long>(inputs.playing_generation),
          inputs.library_atlas_decoded, inputs.playing_cover_decoded);
  }
  if (status != 0) {
    result([FlutterError
        errorWithCode:@"PUBLISH_FAILED"
              message:[NSString
                          stringWithFormat:@"rune_tvos_probe_publish_inputs "
                                           @"returned %d",
                                           status]
              details:nil]);
    return;
  }
  result(@{
    @"snapshotGeneration" : @(inputs.snapshot_generation),
    @"coversGeneration" : @(inputs.covers_generation),
    @"libraryGeneration" : @(inputs.library_generation),
    @"playingGeneration" : @(inputs.playing_generation),
    @"atlasDecoded" : @(inputs.library_atlas_decoded != 0),
    @"playingDecoded" : @(inputs.playing_cover_decoded != 0),
  });
}

- (void)clearInputsWithResult:(FlutterResult)result {
  static ClearInputsFn clear = reinterpret_cast<ClearInputsFn>(
      ResolveHubSymbol("rune_tvos_probe_clear_inputs"));
  if (clear == nullptr) {
    result([FlutterError
        errorWithCode:@"HUB_SYMBOL_MISSING"
              message:@"rune_tvos_probe_clear_inputs was not found"
              details:nil]);
    return;
  }
  clear();
  NSLog(@"RUNE_PROBE P3 inputs cleared");
  result(nil);
}

@end

#endif  // RUNE_GL_TVOS_PROBES
