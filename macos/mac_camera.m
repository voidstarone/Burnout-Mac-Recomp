/* macOS camera for the game's licence-photo booth (runtime/port_camera.h).
 *
 * One AVCaptureSession on the default video device, delivering BGRA frames on
 * a private queue. Each frame is centre-cropped to 4:3 (the game's frame
 * shape), box-filtered down to the size the runtime asked for, and kept as the
 * newest frame; port_camera_read() copies it out under a lock. Access is asked
 * for when the game first opens the camera (while it loads), so the answer is
 * known before the first photo; capture itself starts only for a photo. */
#import <AVFoundation/AVFoundation.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>

#include "port_camera.h"

static pthread_mutex_t g_lock = PTHREAD_MUTEX_INITIALIZER;
static uint8_t *g_frame;     /* newest frame, g_width * g_height * 4 */
static uint32_t g_width, g_height;
static uint64_t g_serial;    /* serial of g_frame; 0 = none yet */
static int g_refused;        /* the user (or macOS) refused access this run */
static int g_failed;         /* the current capture cannot deliver frames */

@interface PortCameraSink : NSObject <AVCaptureVideoDataOutputSampleBufferDelegate>
@end

static AVCaptureSession *g_session;
static PortCameraSink *g_sink;
static dispatch_queue_t g_queue;

/* Average of the source block [x0,x1) x [y0,y1), written as B,G,R,0xFF. */
static void box_pixel(const uint8_t *src, size_t stride, uint32_t x0, uint32_t x1,
                      uint32_t y0, uint32_t y1, uint8_t *out) {
    uint32_t b = 0, g = 0, r = 0, n = 0;
    for (uint32_t y = y0; y < y1; y++) {
        const uint8_t *p = src + y * stride + x0 * 4u;
        for (uint32_t x = x0; x < x1; x++, p += 4) { b += p[0]; g += p[1]; r += p[2]; n++; }
    }
    if (!n) n = 1;
    out[0] = (uint8_t)(b / n); out[1] = (uint8_t)(g / n); out[2] = (uint8_t)(r / n); out[3] = 0xFF;
}

static void scale_into(const uint8_t *src, size_t stride, uint32_t src_w, uint32_t src_h,
                       uint8_t *dst, uint32_t dst_w, uint32_t dst_h) {
    /* Largest dst_w:dst_h rectangle centred in the source. */
    uint32_t crop_w = src_w, crop_h = src_h;
    if ((uint64_t)src_w * dst_h > (uint64_t)src_h * dst_w) crop_w = (uint32_t)((uint64_t)src_h * dst_w / dst_h);
    else crop_h = (uint32_t)((uint64_t)src_w * dst_h / dst_w);
    uint32_t left = (src_w - crop_w) / 2u, top = (src_h - crop_h) / 2u;
    for (uint32_t y = 0; y < dst_h; y++) {
        uint32_t y0 = top + (uint32_t)((uint64_t)y * crop_h / dst_h);
        uint32_t y1 = top + (uint32_t)((uint64_t)(y + 1) * crop_h / dst_h);
        if (y1 <= y0) y1 = y0 + 1;
        for (uint32_t x = 0; x < dst_w; x++) {
            uint32_t x0 = left + (uint32_t)((uint64_t)x * crop_w / dst_w);
            uint32_t x1 = left + (uint32_t)((uint64_t)(x + 1) * crop_w / dst_w);
            if (x1 <= x0) x1 = x0 + 1;
            box_pixel(src, stride, x0, x1, y0, y1, dst + ((size_t)y * dst_w + x) * 4u);
        }
    }
}

@implementation PortCameraSink
- (void)captureOutput:(AVCaptureOutput *)output
    didOutputSampleBuffer:(CMSampleBufferRef)sample
           fromConnection:(AVCaptureConnection *)connection {
    (void)output; (void)connection;
    CVImageBufferRef image = CMSampleBufferGetImageBuffer(sample);
    if (!image || CVPixelBufferGetPixelFormatType(image) != kCVPixelFormatType_32BGRA) return;
    if (CVPixelBufferLockBaseAddress(image, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) return;
    const uint8_t *src = CVPixelBufferGetBaseAddress(image);
    size_t stride = CVPixelBufferGetBytesPerRow(image);
    uint32_t w = (uint32_t)CVPixelBufferGetWidth(image), h = (uint32_t)CVPixelBufferGetHeight(image);
    pthread_mutex_lock(&g_lock);
    if (src && g_frame && w && h) {
        scale_into(src, stride, w, h, g_frame, g_width, g_height);
        g_serial++;
    }
    pthread_mutex_unlock(&g_lock);
    CVPixelBufferUnlockBaseAddress(image, kCVPixelBufferLock_ReadOnly);
}
@end

static void set_flag(int *flag) {
    pthread_mutex_lock(&g_lock);
    *flag = 1;
    pthread_mutex_unlock(&g_lock);
}

static int get_flag(const int *flag) {
    pthread_mutex_lock(&g_lock);
    int value = *flag;
    pthread_mutex_unlock(&g_lock);
    return value;
}

/* macOS attributes camera access to the app responsible for this process: the
 * app bundle when started from it, otherwise whatever started the bare binary
 * (a terminal, an IDE). That app may never have been asked, and a refusal for
 * it is not always remembered, so name it in the hint. */
static void log_refusal(void) {
    NSBundle *bundle = NSBundle.mainBundle;
    NSString *app = bundle.bundleIdentifier
        ? ([bundle objectForInfoDictionaryKey:@"CFBundleName"] ?: bundle.bundleIdentifier) : nil;
    if (app)
        fprintf(stderr, "PORT_CAMERA access refused for %s; allow it in System Settings > "
                "Privacy & Security > Camera. The licence photo uses the game's own picture.\n",
                app.UTF8String);
    else
        fprintf(stderr, "PORT_CAMERA access refused: macOS asks on behalf of the app that started "
                "burnout-mac (a terminal, say); allow that app in System Settings > Privacy & "
                "Security > Camera, or start BurnoutPR.app. The licence photo uses the game's own "
                "picture.\n");
}

/* Records a refusal once per run; later opens report no camera. */
static void refuse(void) {
    pthread_mutex_lock(&g_lock);
    int first = !g_refused;
    g_refused = 1;
    g_failed = 1;
    pthread_mutex_unlock(&g_lock);
    if (first) log_refusal();
}

static int access_refused(void) {
    AVAuthorizationStatus s = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
    if (s == AVAuthorizationStatusDenied || s == AVAuthorizationStatusRestricted) refuse();
    return get_flag(&g_refused);
}

/* Asks for access when the user has not decided yet (macOS shows its prompt
 * once; concurrent requests share it). `granted` runs when access is given. */
static void request_access(void (^granted)(void)) {
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo completionHandler:^(BOOL ok) {
        if (!ok) { refuse(); return; }
        if (granted) granted();
    }];
}

int port_camera_present(char *name, size_t name_size) {
    @autoreleasepool {
        AVCaptureDevice *device = [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo];
        if (!device || access_refused()) return 0;
        if ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo] ==
            AVAuthorizationStatusNotDetermined)
            request_access(nil);
        if (name && name_size) {
            const char *n = device.localizedName.UTF8String ? device.localizedName.UTF8String : "Camera";
            strncpy(name, n, name_size - 1);
            name[name_size - 1] = 0;
        }
        return 1;
    }
}

/* Runs on g_queue. */
static void begin_session(void) {
    if (g_session) return;
    AVCaptureDevice *device = [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo];
    NSError *error = nil;
    AVCaptureDeviceInput *input = device ? [AVCaptureDeviceInput deviceInputWithDevice:device error:&error] : nil;
    if (!input) {
        fprintf(stderr, "PORT_CAMERA cannot open the camera: %s\n",
                error ? error.localizedDescription.UTF8String : "no device");
        set_flag(&g_failed);
        return;
    }
    AVCaptureSession *session = [[AVCaptureSession alloc] init];
    [session beginConfiguration];
    if ([session canSetSessionPreset:AVCaptureSessionPreset640x480])
        session.sessionPreset = AVCaptureSessionPreset640x480;
    AVCaptureVideoDataOutput *output = [[AVCaptureVideoDataOutput alloc] init];
    output.videoSettings = @{ (id)kCVPixelBufferPixelFormatTypeKey : @(kCVPixelFormatType_32BGRA) };
    output.alwaysDiscardsLateVideoFrames = YES;
    if (!g_sink) g_sink = [[PortCameraSink alloc] init];
    [output setSampleBufferDelegate:g_sink queue:g_queue];
    if (![session canAddInput:input] || ![session canAddOutput:output]) {
        [session commitConfiguration];
        fprintf(stderr, "PORT_CAMERA the camera cannot be used for capture\n");
        set_flag(&g_failed);
        return;
    }
    [session addInput:input];
    [session addOutput:output];
    [session commitConfiguration];
    [session startRunning];
    g_session = session;
    fprintf(stderr, "PORT_CAMERA capturing from \"%s\"\n", device.localizedName.UTF8String);
}

int port_camera_start(uint32_t width, uint32_t height) {
    if (!width || !height || access_refused()) return -1;
    pthread_mutex_lock(&g_lock);
    if (!g_frame || g_width != width || g_height != height) {
        uint8_t *frame = realloc(g_frame, (size_t)width * height * 4u);
        if (!frame) { pthread_mutex_unlock(&g_lock); return -1; }
        g_frame = frame;
        g_width = width;
        g_height = height;
    }
    g_failed = 0;
    pthread_mutex_unlock(&g_lock);
    static dispatch_once_t once;
    dispatch_once(&once, ^{ g_queue = dispatch_queue_create("port.camera", DISPATCH_QUEUE_SERIAL); });
    /* Already allowed: queue the session directly, so a stop queued before
     * this start cannot run after it. */
    if ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo] == AVAuthorizationStatusAuthorized) {
        dispatch_async(g_queue, ^{ begin_session(); });
        return 0;
    }
    request_access(^{ dispatch_async(g_queue, ^{ begin_session(); }); });
    return 0;
}

void port_camera_stop(void) {
    if (!g_queue) return;
    dispatch_async(g_queue, ^{
        if (!g_session) return;
        [g_session stopRunning];
        g_session = nil;
    });
}

int port_camera_read(uint8_t *dst, uint32_t pitch, uint64_t *serial) {
    int copied = 0;
    pthread_mutex_lock(&g_lock);
    if (g_failed)
        copied = -1;
    else if (g_frame && g_serial && g_serial != *serial && pitch >= g_width * 4u) {
        for (uint32_t y = 0; y < g_height; y++)
            memcpy(dst + (size_t)y * pitch, g_frame + (size_t)y * g_width * 4u, (size_t)g_width * 4u);
        *serial = g_serial;
        copied = 1;
    }
    pthread_mutex_unlock(&g_lock);
    return copied;
}
