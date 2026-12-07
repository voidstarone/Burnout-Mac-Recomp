/* macOS audio output for the DirectSound mixer (runtime/dsound_thunk.cpp):
 * one CoreAudio default-output AudioUnit, float interleaved, whose render
 * callback pulls dsoundt_mix(). Mirror of runtime/android_audio_out.c (AAudio). */
#include <AudioToolbox/AudioToolbox.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

void dsoundt_mix(float *out, uint32_t frames);

static AudioUnit g_unit;
static uint32_t g_rate, g_channels;
/* PORT_AUDIO_MUTE=1 (--mute): the mixer still runs, so the game's sound
 * timing is unchanged, but silence is played. For extra copies on one Mac. */
static int g_mute;

static OSStatus on_render(void *ref, AudioUnitRenderActionFlags *flags,
                          const AudioTimeStamp *ts, UInt32 bus, UInt32 frames,
                          AudioBufferList *data) {
    (void)ref; (void)flags; (void)ts; (void)bus;
    if (data->mNumberBuffers > 0 && data->mBuffers[0].mData) {
        dsoundt_mix((float *)data->mBuffers[0].mData, frames);
        if (g_mute) memset(data->mBuffers[0].mData, 0, data->mBuffers[0].mDataByteSize);
    }
    return noErr;
}

/* Returns 0 when the output is running. */
int port_audio_start(uint32_t rate, uint32_t channels) {
    if (g_unit) return 0;
    const char *mute = getenv("PORT_AUDIO_MUTE");
    g_mute = mute && mute[0] && mute[0] != '0';
    AudioComponentDescription desc = {
        kAudioUnitType_Output, kAudioUnitSubType_DefaultOutput,
        kAudioUnitManufacturer_Apple, 0, 0 };
    AudioComponent comp = AudioComponentFindNext(NULL, &desc);
    if (!comp) { fprintf(stderr, "PORT_AUDIO no default output component\n"); return -1; }
    if (AudioComponentInstanceNew(comp, &g_unit) != noErr) { g_unit = NULL; return -1; }

    AudioStreamBasicDescription fmt = {0};
    fmt.mSampleRate       = (double)rate;
    fmt.mFormatID         = kAudioFormatLinearPCM;
    fmt.mFormatFlags      = kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked;
    fmt.mChannelsPerFrame = (UInt32)channels;
    fmt.mBitsPerChannel   = 32;
    fmt.mBytesPerFrame    = 4 * channels;
    fmt.mFramesPerPacket  = 1;
    fmt.mBytesPerPacket   = fmt.mBytesPerFrame;

    if (AudioUnitSetProperty(g_unit, kAudioUnitProperty_StreamFormat,
                             kAudioUnitScope_Input, 0, &fmt, sizeof fmt) != noErr) {
        fprintf(stderr, "PORT_AUDIO device did not accept %u Hz / %u channels\n",
                (unsigned)rate, (unsigned)channels);
        AudioComponentInstanceDispose(g_unit); g_unit = NULL;
        return -1;
    }
    AURenderCallbackStruct cb = { on_render, NULL };
    if (AudioUnitSetProperty(g_unit, kAudioUnitProperty_SetRenderCallback,
                             kAudioUnitScope_Input, 0, &cb, sizeof cb) != noErr ||
        AudioUnitInitialize(g_unit) != noErr ||
        AudioOutputUnitStart(g_unit) != noErr) {
        fprintf(stderr, "PORT_AUDIO start failed\n");
        AudioComponentInstanceDispose(g_unit); g_unit = NULL;
        return -1;
    }
    g_rate = rate; g_channels = channels;
    fprintf(stderr, "PORT_AUDIO CoreAudio output running: %u Hz, %u channels\n",
            (unsigned)rate, (unsigned)channels);
    return 0;
}
