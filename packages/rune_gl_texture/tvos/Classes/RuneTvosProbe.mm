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
  uint64_t session;
  uint64_t snapshot_generation;
  uint64_t covers_generation;
  uint64_t library_generation;
  uint64_t playing_generation;
  uint8_t library_atlas_decoded;
  uint8_t playing_cover_decoded;
};

using PublishInputsFn = int32_t (*)(uint64_t,
                                    const char*,
                                    uint32_t,
                                    uint32_t,
                                    uint32_t,
                                    ProbeInputs*);
using ClearInputsFn = int32_t (*)(uint64_t);

// What rune_tvos_probe_clear_inputs returns.
constexpr int32_t kClearedEverything = 0;
constexpr int32_t kClearLeftOtherProducer = 1;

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
// opened before the process-wide pass, so that pass shows what is visible on
// its own when a probe session begins, which is later than plugin load: the
// lines say so. Returns how many the process-wide lookup found.
int LogHubSymbolLookup() {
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
  NSLog(@"RUNE_PROBE P4b lookup=RTLD_DEFAULT when=session_begin found=%d of "
        @"%zu",
        default_found, sizeof(kHubSymbols) / sizeof(kHubSymbols[0]));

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
  return default_found;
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
@property(nonatomic, strong) FlutterMethodChannel* channel;
// The session begun and not ended, or 0. The probe page ends one before it
// begins the next.
@property(nonatomic, assign) int64_t openSession;
@property(nonatomic, assign) int64_t lastSession;
// The tokens of the lifecycle observers, held while a session is open.
@property(nonatomic, strong) NSMutableArray<id<NSObject>>* observers;

@end

@implementation RuneTvosProbe

+ (void)registerWithRegistrar:(NSObject<FlutterPluginRegistrar>*)registrar {
  FlutterMethodChannel* channel =
      [FlutterMethodChannel methodChannelWithName:kProbeChannelName
                                  binaryMessenger:[registrar messenger]];
  RuneTvosProbe* instance = [[RuneTvosProbe alloc] init];
  instance.textureRegistry = [registrar textures];
  instance.textures = [NSMutableDictionary dictionary];
  instance.channel = channel;
  instance.observers = [NSMutableArray array];
  // The messenger keeps the handler, and the handler keeps the probe object,
  // until the engine lets go of the plugin.
  [channel setMethodCallHandler:^(FlutterMethodCall* call,
                                  FlutterResult result) {
    [instance handleMethodCall:call result:result];
  }];
  // The engine tells a published object when it detaches.
  [registrar publish:instance];
}

- (void)detachFromEngineForRegistrar:
    (NSObject<FlutterPluginRegistrar>*)registrar {
  (void)registrar;
  [self.channel setMethodCallHandler:nil];
  [self closeSessionBecause:"engine_detached"];
}

// Gives back what an open session holds here. `reason` is why it was not the
// page that ended it.
- (void)closeSessionBecause:(const char*)reason {
  if (self.openSession == 0) {
    return;
  }
  for (NSNumber* key in self.textures.allKeys) {
    [self removeTextureForKey:key];
  }
  [self removeObservers];
  NSLog(@"RUNE_PROBE session end id=%lld reason=%s observers=%lu",
        self.openSession, reason,
        static_cast<unsigned long>(self.observers.count));
  self.openSession = 0;
}

- (void)addObservers {
  if (self.observers.count > 0) {
    return;
  }
  NSNotificationCenter* center = [NSNotificationCenter defaultCenter];
  [self.observers
      addObject:[center
                    addObserverForName:UIApplicationWillResignActiveNotification
                                object:nil
                                 queue:nil
                            usingBlock:^(NSNotification* notification) {
                              (void)notification;
                              NSLog(@"RUNE_PROBE app willResignActive");
                            }]];
  [self.observers
      addObject:[center
                    addObserverForName:UIApplicationDidBecomeActiveNotification
                                object:nil
                                 queue:nil
                            usingBlock:^(NSNotification* notification) {
                              (void)notification;
                              NSLog(@"RUNE_PROBE app didBecomeActive");
                            }]];
}

- (void)removeObservers {
  NSNotificationCenter* center = [NSNotificationCenter defaultCenter];
  for (id<NSObject> observer in self.observers) {
    [center removeObserver:observer];
  }
  [self.observers removeAllObjects];
}

- (void)beginSessionWithResult:(FlutterResult)result {
  // A hot restart drops the page without its endSession.
  [self closeSessionBecause:"abandoned"];
  self.lastSession += 1;
  const int64_t session = self.lastSession;
  self.openSession = session;
  [self addObservers];
  NSLog(@"RUNE_PROBE session begin id=%lld observers=%lu", session,
        static_cast<unsigned long>(self.observers.count));
  const int found = LogHubSymbolLookup();
  result(@{
    @"session" : @(session),
    @"symbolsFound" : @(found),
    @"symbolsTotal" : @(sizeof(kHubSymbols) / sizeof(kHubSymbols[0])),
  });
}

- (void)endSessionWithArgs:(NSDictionary* _Nullable)args
                    result:(FlutterResult)result {
  int64_t session = 0;
  if (args == nil || !LookupInt64(args, @"session", &session)) {
    result([FlutterError errorWithCode:@"INVALID_ARGS"
                               message:@"endSession requires session"
                               details:nil]);
    return;
  }
  if (session == 0 || session != self.openSession) {
    NSLog(@"RUNE_PROBE session end id=%lld ignored: open session is %lld",
          session, self.openSession);
    result(@NO);
    return;
  }
  [self removeObservers];
  self.openSession = 0;
  NSLog(@"RUNE_PROBE session end id=%lld observers=%lu textures=%lu "
        @"live_instances=%lld live_timers=%lld live_buffers=%lld",
        session, static_cast<unsigned long>(self.observers.count),
        static_cast<unsigned long>(self.textures.count),
        g_live_instances.load(), g_live_timers.load(), g_live_buffers.load());
  result(@YES);
}

// Answers `result` with an error and returns NO when no session is open, so
// nothing is made or logged for a caller that did not begin one.
- (BOOL)hasSessionForMethod:(NSString*)method result:(FlutterResult)result {
  if (self.openSession != 0) {
    return YES;
  }
  result([FlutterError
      errorWithCode:@"NO_SESSION"
            message:[NSString
                        stringWithFormat:@"%@ needs beginSession first", method]
            details:nil]);
  return NO;
}

- (void)handleMethodCall:(FlutterMethodCall*)call result:(FlutterResult)result {
  NSString* method = call.method;
  NSDictionary* args =
      [call.arguments isKindOfClass:[NSDictionary class]] ? call.arguments : nil;

  if ([method isEqualToString:@"beginSession"]) {
    [self beginSessionWithResult:result];
  } else if ([method isEqualToString:@"endSession"]) {
    [self endSessionWithArgs:args result:result];
  } else if ([method isEqualToString:@"createDebugTexture"]) {
    if (![self hasSessionForMethod:method result:result]) {
      return;
    }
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
    if (![self hasSessionForMethod:method result:result]) {
      return;
    }
    [self publishInputsWithArgs:args result:result];
  } else if ([method isEqualToString:@"clearInputs"]) {
    [self clearInputsWithArgs:args result:result];
  } else if ([method isEqualToString:@"mark"]) {
    if (![self hasSessionForMethod:method result:result]) {
      return;
    }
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
  [self removeTextureForKey:@(textureId)];
  result(nil);
}

- (void)removeTextureForKey:(NSNumber*)key {
  RuneTvosProbeTexture* texture = self.textures[key];
  if (texture == nil) {
    return;
  }
  [self.textures removeObjectForKey:key];
  // Production stops and queued notifications turn into no-ops before the
  // registry lets go of the texture.
  [texture stop];
  [self.textureRegistry unregisterTexture:key.longLongValue];
  NSLog(@"RUNE_PROBE P1 unregisterTexture inst=%lld textureId=%lld",
        texture.instanceId, key.longLongValue);
}

- (void)publishInputsWithArgs:(NSDictionary* _Nullable)args
                       result:(FlutterResult)result {
  int64_t session = 0;
  int64_t tier = 0;
  int64_t variant = 0;
  int64_t frameIndex = 0;
  id scene = args[@"sceneId"];
  if (args == nil || ![scene isKindOfClass:[NSString class]] ||
      !LookupInt64(args, @"session", &session) || session < 0 ||
      !LookupInt64(args, @"tier", &tier) ||
      !LookupInt64(args, @"variant", &variant) ||
      !LookupInt64(args, @"frameIndex", &frameIndex) || tier < 0 ||
      variant < 0 || frameIndex < 0) {
    result([FlutterError
        errorWithCode:@"INVALID_ARGS"
              message:@"publishInputs requires session, sceneId, tier, "
                      @"variant, frameIndex"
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
      publish(static_cast<uint64_t>(session), [(NSString*)scene UTF8String],
              static_cast<uint32_t>(tier), static_cast<uint32_t>(variant),
              static_cast<uint32_t>(frameIndex), &inputs);
  if (status != 0 || (frameIndex % 60) == 0) {
    NSLog(@"RUNE_PROBE P3 inputs session=%lld scene=%@ tier=%lld variant=%lld "
          @"frame_index=%lld status=%d inputs_session=%llu "
          @"snapshot_generation=%llu "
          @"covers_generation=%llu library_generation=%llu "
          @"playing_generation=%llu atlas_decoded=%d playing_decoded=%d",
          session, scene, tier, variant, frameIndex, status,
          static_cast<unsigned long long>(inputs.session),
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
    @"session" : @(inputs.session),
    @"snapshotGeneration" : @(inputs.snapshot_generation),
    @"coversGeneration" : @(inputs.covers_generation),
    @"libraryGeneration" : @(inputs.library_generation),
    @"playingGeneration" : @(inputs.playing_generation),
    @"atlasDecoded" : @(inputs.library_atlas_decoded != 0),
    @"playingDecoded" : @(inputs.playing_cover_decoded != 0),
  });
}

- (void)clearInputsWithArgs:(NSDictionary* _Nullable)args
                     result:(FlutterResult)result {
  int64_t session = 0;
  if (args == nil || !LookupInt64(args, @"session", &session) || session < 0) {
    result([FlutterError errorWithCode:@"INVALID_ARGS"
                               message:@"clearInputs requires session"
                               details:nil]);
    return;
  }
  static ClearInputsFn clear = reinterpret_cast<ClearInputsFn>(
      ResolveHubSymbol("rune_tvos_probe_clear_inputs"));
  if (clear == nullptr) {
    result([FlutterError
        errorWithCode:@"HUB_SYMBOL_MISSING"
              message:@"rune_tvos_probe_clear_inputs was not found"
              details:nil]);
    return;
  }
  const int32_t status = clear(static_cast<uint64_t>(session));
  const char* outcome = "not the owner, nothing touched";
  if (status == kClearedEverything) {
    outcome = "cleared";
  } else if (status == kClearLeftOtherProducer) {
    outcome = "cleared its own, left another producer's";
  }
  NSLog(@"RUNE_PROBE P3 inputs clear session=%lld status=%d (%s)", session,
        status, outcome);
  result(@(status >= 0));
}

@end

#endif  // RUNE_GL_TVOS_PROBES
