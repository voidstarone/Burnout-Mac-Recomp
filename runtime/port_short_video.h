/* A one-frame cut of an EA VP6 video (the game's VIDEOS\*.VP6 container).
 *
 * The game's unskippable videos can be passed quickly by letting it play a
 * copy that ends after its first frame: the game's own playback and
 * end-of-video handling run unchanged. The copy is derived on the player's
 * machine from the player's file; nothing of it ships with the port. */
#ifndef PORT_SHORT_VIDEO_H
#define PORT_SHORT_VIDEO_H

/* Writes to `destination` the header chunks of `source` (frame count set to
 * one), the first key frame of every video stream, and the audio headers and
 * end markers without any audio data (the cut is silent). Returns 0, or -1 when the
 * source cannot be read, is not such a container, or the copy cannot be
 * written (nothing is left behind then). */
int psv_write_first_frame(const char *source, const char *destination);

#endif
