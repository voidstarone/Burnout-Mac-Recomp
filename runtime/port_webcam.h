/* The game's licence-photo webcam, fed from the platform camera.
 *
 * The original builds a DirectShow capture graph (CLSID_FilterGraph,
 * CaptureGraphBuilder2, the video-input device category) that feeds its own
 * renderer filter. It only selects a device whose DevicePath equals the
 * "Webcam" key of its config.ini, which nothing ever writes, and this runtime
 * has no DirectShow, so the photo booth always shows its "no camera" screen.
 *
 * Instead, two functions of the game's webcam object are replaced:
 *   Open (0x00839BB0)      opens the platform camera (runtime/port_camera.h),
 *                          sizes the game's frame buffers through the game's
 *                          own routine, and installs a minimal IMediaControl;
 *   GetFrame (0x00839E70)  copies the newest platform frame into the game's
 *                          frame buffer, then runs the original body. When
 *                          the camera will never deliver a frame (access
 *                          refused), it marks the webcam absent as the
 *                          original does for a lost device, so the photo uses
 *                          the game's own picture rather than a blank frame.
 * The IMediaControl lives in guest memory with trap-address methods: Run
 * starts capture, Stop/StopWhenReady and the final Release stop it. Its other
 * methods are named stops (the game does not call them).
 *
 * Without a platform camera both replacements run the original code, so the
 * game behaves exactly as before. */
#ifndef PORT_WEBCAM_H
#define PORT_WEBCAM_H
#include <stdint.h>

#define PWC_TRAP_BASE 0x6e500000u
#define PWC_TRAP_LIMIT 0x6e501000u

/* Game functions this module replaces (keep in the JIT override list). */
#define PWC_OPEN_VA 0x00839BB0u
#define PWC_GET_FRAME_VA 0x00839E70u

static inline int port_webcam_is_trap(uint32_t va) {
    return va >= PWC_TRAP_BASE && va < PWC_TRAP_LIMIT;
}

/* One IMediaControl method call through a trap address. args[0] is `this`.
 * Returns the stdcall argument bytes to pop (including `this`), or -1 for a
 * named stop; *what names the method either way. */
int port_webcam_call(uint32_t trap, const uint32_t *args, uint32_t *result,
                     const char **what);

/* Called at the entry of PWC_OPEN_VA / PWC_GET_FRAME_VA on a guest thread.
 * Returns 1 when the call was completed here (*next_va is the return
 * address), 0 to run the original body. *abandoned is set when a guest call
 * made here left through an exception. */
int port_webcam_hook(uint32_t va, uint32_t *next_va, int *abandoned);

#endif
