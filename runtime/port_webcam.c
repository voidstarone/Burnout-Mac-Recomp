/* The game's licence-photo webcam, fed from the platform camera. See
 * port_webcam.h for what is replaced and why. Game addresses and object
 * offsets are for BurnoutParadise.exe 1.1.0.0. */
#include <stdio.h>
#include <string.h>

#include "recomp_types.h"
#include "port_camera.h"
#include "port_webcam.h"

int port_guest_stdcall(uint32_t va, const uint32_t *args, uint32_t count, uint32_t *result);

/* bool __stdcall SetFrameSize(eax = width, ecx = height, Webcam *):
 * records the size and allocates the frame buffers that are still NULL. The
 * renderer filter's SetMediaType calls it on the original path. */
#define GAME_SET_FRAME_SIZE 0x008391C0u

/* Webcam object fields. */
#define W_MEDIA_CONTROL 0x40Cu /* IMediaControl * */
#define W_WIDTH 0x424u
#define W_HEIGHT 0x428u
#define W_NAME 0x444u          /* device friendly name, ANSI */
#define W_NAME_SIZE 0x100u
#define W_BUFFERS 0x54Cu       /* frame buffer pointers, see W_BUFFER_INDEX */
#define W_BUFFER_INDEX 0x560u
#define W_PRESENT 0x568u       /* dword: 1 = camera opened */
#define W_OPEN 0x56Cu          /* byte: graph built */
#define W_FRAME 0x570u         /* dword: frame counter, -1 = no frame yet */
#define W_STARTING 0x578u      /* byte: set by Open, cleared after Run */

/* The game rates 160x120 highest among the sizes a camera offers, and its
 * preview and photo images are 160x120. */
#define FRAME_WIDTH 160u
#define FRAME_HEIGHT 120u

/* Guest memory for the IMediaControl object (inside the free range that
 * follows the trap addresses). */
#define MC_VTABLE 0x6e510000u
#define MC_OBJECT (MC_VTABLE + 4u * MC_SLOTS)

#define S_OK_ 0x00000000u
#define E_FAIL_ 0x80004005u
#define E_POINTER_ 0x80004003u
#define E_NOINTERFACE_ 0x80004002u
#define STATE_STOPPED 0u
#define STATE_RUNNING 2u

enum {
    MC_QUERY_INTERFACE, MC_ADD_REF, MC_RELEASE,
    MC_GET_TYPE_INFO_COUNT, MC_GET_TYPE_INFO, MC_GET_IDS_OF_NAMES, MC_INVOKE,
    MC_RUN, MC_PAUSE, MC_STOP, MC_GET_STATE, MC_RENDER_FILE,
    MC_ADD_SOURCE_FILTER, MC_GET_FILTER_COLLECTION,
    MC_GET_REG_FILTER_COLLECTION, MC_STOP_WHEN_READY, MC_SLOTS
};

static const struct { const char *name; uint32_t arg_bytes; } k_methods[MC_SLOTS] = {
    { "IMediaControl::QueryInterface", 12 }, { "IMediaControl::AddRef", 4 },
    { "IMediaControl::Release", 4 }, { "IMediaControl::GetTypeInfoCount", 8 },
    { "IMediaControl::GetTypeInfo", 16 }, { "IMediaControl::GetIDsOfNames", 24 },
    { "IMediaControl::Invoke", 36 }, { "IMediaControl::Run", 4 },
    { "IMediaControl::Pause", 4 }, { "IMediaControl::Stop", 4 },
    { "IMediaControl::GetState", 12 }, { "IMediaControl::RenderFile", 8 },
    { "IMediaControl::AddSourceFilter", 12 },
    { "IMediaControl::get_FilterCollection", 8 },
    { "IMediaControl::get_RegFilterCollection", 8 },
    { "IMediaControl::StopWhenReady", 4 },
};

/* IUnknown, IDispatch, IMediaControl (in-memory GUID byte order). */
static const uint8_t k_iids[3][16] = {
    { 0x00,0x00,0x00,0x00, 0x00,0x00, 0x00,0x00, 0xC0,0x00,0x00,0x00,0x00,0x00,0x00,0x46 },
    { 0x00,0x04,0x02,0x00, 0x00,0x00, 0x00,0x00, 0xC0,0x00,0x00,0x00,0x00,0x00,0x00,0x46 },
    { 0xB1,0x68,0xA8,0x56, 0xD4,0x0A, 0xCE,0x11, 0xB0,0x3A,0x00,0x20,0xAF,0x0B,0xA7,0x70 },
};

static uint32_t g_refs;
static int g_running;
static int g_failed; /* Run could not start capture, or capture gave up */
static uint64_t g_serial;

static int have_camera(void) {
    return port_camera_present && port_camera_start && port_camera_stop && port_camera_read;
}

static void stop_capture(void) {
    if (g_running) port_camera_stop();
    g_running = 0;
}

static uint32_t create_media_control(void) {
    for (uint32_t i = 0; i < MC_SLOTS; i++)
        MEM32(MC_VTABLE + 4u * i) = PWC_TRAP_BASE + 16u * i;
    MEM32(MC_OBJECT) = MC_VTABLE;
    g_refs = 1;
    return MC_OBJECT;
}

/* Completes a replaced stdcall function: pops the return address and
 * `arg_bytes`, returns `eax`. */
static int complete(uint32_t arg_bytes, uint32_t eax, uint32_t *next_va) {
    g_eax = eax;
    *next_va = MEM32(g_esp);
    g_esp += 4u + arg_bytes;
    return 1;
}

/* bool __stdcall Open(Webcam *). */
static int open_camera(uint32_t *next_va, int *abandoned) {
    char name[W_NAME_SIZE];
    if (!have_camera() || !port_camera_present(name, sizeof(name))) return 0;
    uint32_t webcam = MEM32(g_esp + 4u), sized = 0;
    g_eax = FRAME_WIDTH;
    g_ecx = FRAME_HEIGHT;
    if (port_guest_stdcall(GAME_SET_FRAME_SIZE, &webcam, 1, &sized)) {
        *abandoned = 1;
        *next_va = g_next;
        return 1;
    }
    uint32_t buffer = MEM32(webcam + W_BUFFERS + 4u * MEM32(webcam + W_BUFFER_INDEX));
    if (!(sized & 0xFFu) || !buffer) {
        fprintf(stderr, "PORT_WEBCAM frame buffers not allocated\n");
        return complete(4, 0, next_va);
    }
    name[sizeof(name) - 1] = 0;
    memcpy((void *)ADDR(webcam + W_NAME), name, strlen(name) + 1);
    MEM32(webcam + W_MEDIA_CONTROL) = create_media_control();
    g_failed = 0;
    MEM8(webcam + W_STARTING) = 1;
    MEM32(webcam + W_PRESENT) = 1;
    MEM8(webcam + W_OPEN) = 1;
    fprintf(stderr, "PORT_WEBCAM opened \"%s\" %ux%u\n", name, FRAME_WIDTH, FRAME_HEIGHT);
    return complete(4, 1, next_va);
}

/* The camera will never deliver a frame (access refused, or it could not be
 * opened): mark the webcam absent, as the original does when DirectShow
 * reports the device lost. The game then stops asking for frames and the
 * photo uses its own picture instead of the never-filled (white) frame. */
static void lose_camera(uint32_t webcam) {
    stop_capture();
    g_failed = 0;
    MEM32(webcam + W_FRAME) = 0xFFFFFFFFu;
    MEM32(webcam + W_PRESENT) = 0;
    fprintf(stderr, "PORT_WEBCAM camera unavailable; the photo uses the game's own picture\n");
}

/* bool GetFrame(eax = Webcam *, ecx = Frame *): refresh the frame buffer and
 * let the original fill in the frame description. */
static void refresh_frame(uint32_t webcam) {
    if (MEM32(webcam + W_PRESENT) != 1 || !MEM8(webcam + W_OPEN)) return;
    if (g_failed) { lose_camera(webcam); return; }
    if (!g_running) return;
    if (MEM32(webcam + W_WIDTH) != FRAME_WIDTH || MEM32(webcam + W_HEIGHT) != FRAME_HEIGHT) return;
    uint32_t buffer = MEM32(webcam + W_BUFFERS + 4u * MEM32(webcam + W_BUFFER_INDEX));
    if (!buffer) return;
    int read = port_camera_read((uint8_t *)ADDR(buffer), FRAME_WIDTH * 4u, &g_serial);
    if (read < 0) lose_camera(webcam);
    else if (read) MEM32(webcam + W_FRAME) += 1u; /* -1 (no frame yet) becomes 0 */
}

int port_webcam_hook(uint32_t va, uint32_t *next_va, int *abandoned) {
    *abandoned = 0;
    if (va == PWC_OPEN_VA) return open_camera(next_va, abandoned);
    if (va == PWC_GET_FRAME_VA && have_camera()) refresh_frame(g_eax);
    return 0;
}

static uint32_t query_interface(const uint32_t *args) {
    if (!args[2]) return E_POINTER_;
    MEM32(args[2]) = 0;
    for (unsigned i = 0; i < 3; i++) {
        if (memcmp((const void *)ADDR(args[1]), k_iids[i], 16) == 0) {
            g_refs++;
            MEM32(args[2]) = args[0];
            return S_OK_;
        }
    }
    return E_NOINTERFACE_;
}

int port_webcam_call(uint32_t trap, const uint32_t *args, uint32_t *result,
                     const char **what) {
    uint32_t slot = (trap - PWC_TRAP_BASE) / 16u;
    if ((trap - PWC_TRAP_BASE) % 16u || slot >= MC_SLOTS || args[0] != MC_OBJECT) {
        *what = "IMediaControl::?";
        return -1;
    }
    *what = k_methods[slot].name;
    switch (slot) {
    case MC_QUERY_INTERFACE: *result = query_interface(args); break;
    case MC_ADD_REF: *result = ++g_refs; break;
    case MC_RELEASE:
        if (g_refs && --g_refs == 0) stop_capture();
        *result = g_refs;
        break;
    case MC_RUN:
        if (!g_running) {
            g_running = port_camera_start(FRAME_WIDTH, FRAME_HEIGHT) == 0;
            g_failed = !g_running;
        }
        *result = g_running ? S_OK_ : E_FAIL_;
        break;
    case MC_STOP:
    case MC_STOP_WHEN_READY:
        stop_capture();
        *result = S_OK_;
        break;
    case MC_GET_STATE:
        if (!args[2]) { *result = E_POINTER_; break; }
        MEM32(args[2]) = g_running ? STATE_RUNNING : STATE_STOPPED;
        *result = S_OK_;
        break;
    default:
        return -1;
    }
    return (int)k_methods[slot].arg_bytes;
}
