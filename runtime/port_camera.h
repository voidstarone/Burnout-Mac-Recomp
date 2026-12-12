/* Platform camera for the game's licence-photo booth.
 *
 * Implemented once per platform (macos/mac_camera.m). The symbols are weak in
 * the runtime: a platform that does not provide them has no camera, and the
 * game takes its own "no camera" path exactly as it does today.
 *
 * Frames are delivered as rows of B,G,R,0xFF bytes (the game's A8R8G8B8 frame
 * layout), already scaled to the size passed to port_camera_start(). All
 * functions may be called from any thread; none of them runs guest code. */
#ifndef PORT_CAMERA_H
#define PORT_CAMERA_H
#include <stddef.h>
#include <stdint.h>

/* 1 when a camera exists and the user has not refused access to it; its name
 * is written to `name` (NUL-terminated, truncated to `name_size`). When the
 * user has not decided yet, asks for access without waiting for the answer. */
int port_camera_present(char *name, size_t name_size) __attribute__((weak));

/* Starts delivering frames of width x height. Returns 0 when capture runs or
 * is waiting for the user's permission, -1 when it cannot start. Calling it
 * while capture runs is a no-op. */
int port_camera_start(uint32_t width, uint32_t height) __attribute__((weak));

/* Stops delivering frames. A no-op when capture is not running. */
void port_camera_stop(void) __attribute__((weak));

/* Copies the newest frame into `dst` (height rows of `pitch` bytes) when it
 * is newer than *serial, then updates *serial. Returns 1 when a frame was
 * copied, 0 otherwise, and -1 when the capture started last will never
 * deliver one (access refused, or the camera could not be opened). */
int port_camera_read(uint8_t *dst, uint32_t pitch, uint64_t *serial) __attribute__((weak));

#endif
