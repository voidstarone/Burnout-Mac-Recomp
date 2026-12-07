/* Game controllers on macOS: see mac_gamepad.h. Built with ARC. */
#import <Foundation/Foundation.h>
#import <GameController/GameController.h>
#include <stdio.h>
#include <string.h>

#include "port_host_api.h"
#include "mac_gamepad.h"

extern int port_set_gamepad_state(const port_gamepad_state *state);

/* --- GCExtendedGamepad -> port_gamepad_state ---------------------------- */
static void set_bit(uint32_t *mask, int bit, GCControllerButtonInput *button) {
    if (button.isPressed) *mask |= 1u << (uint32_t)bit;
}

/* Axes follow the host API: sticks [-1, +1] with Y positive *down* (the
 * image's XInput bridge flips it), triggers [0, 1], no deadzone. */
static port_gamepad_state state_from_gamepad(GCExtendedGamepad *pad) {
    port_gamepad_state st;
    memset(&st, 0, sizeof st);
    st.abi_version = PORT_HOST_API_ABI;
    st.axis_count = PORT_AXIS_COUNT;
    if (!pad) return st;
    st.connected = 1;

    uint32_t dpad = 0;
    set_bit(&dpad, PORT_PAD_DPAD_UP, pad.dpad.up);
    set_bit(&dpad, PORT_PAD_DPAD_DOWN, pad.dpad.down);
    set_bit(&dpad, PORT_PAD_DPAD_LEFT, pad.dpad.left);
    set_bit(&dpad, PORT_PAD_DPAD_RIGHT, pad.dpad.right);

    uint32_t buttons = dpad;
    set_bit(&buttons, PORT_PAD_START, pad.buttonMenu);
    if (pad.buttonOptions) set_bit(&buttons, PORT_PAD_BACK, pad.buttonOptions);
    if (pad.leftThumbstickButton) set_bit(&buttons, PORT_PAD_LEFT_THUMB, pad.leftThumbstickButton);
    if (pad.rightThumbstickButton) set_bit(&buttons, PORT_PAD_RIGHT_THUMB, pad.rightThumbstickButton);
    set_bit(&buttons, PORT_PAD_LEFT_SHOULDER, pad.leftShoulder);
    set_bit(&buttons, PORT_PAD_RIGHT_SHOULDER, pad.rightShoulder);
    set_bit(&buttons, PORT_PAD_A, pad.buttonA);
    set_bit(&buttons, PORT_PAD_B, pad.buttonB);
    set_bit(&buttons, PORT_PAD_X, pad.buttonX);
    set_bit(&buttons, PORT_PAD_Y, pad.buttonY);

    st.buttons = buttons;
    st.dpad = dpad;
    st.axis[PORT_AXIS_LEFT_X] = pad.leftThumbstick.xAxis.value;
    st.axis[PORT_AXIS_LEFT_Y] = -pad.leftThumbstick.yAxis.value;
    st.axis[PORT_AXIS_RIGHT_X] = pad.rightThumbstick.xAxis.value;
    st.axis[PORT_AXIS_RIGHT_Y] = -pad.rightThumbstick.yAxis.value;
    st.axis[PORT_AXIS_LEFT_TRIGGER] = pad.leftTrigger.value;
    st.axis[PORT_AXIS_RIGHT_TRIGGER] = pad.rightTrigger.value;
    return st;
}

static void push_state(GCExtendedGamepad *pad) {
    port_gamepad_state st = state_from_gamepad(pad);
    int rc = port_set_gamepad_state(&st);
    if (rc) fprintf(stderr, "PORT_NOTE gamepad: port_set_gamepad_state -> %d\n", rc);
}

/* --- which controller this copy reads ----------------------------------- */
@interface MacGamepadReader : NSObject
- (instancetype)initWithSlot:(unsigned)slot;
@end

@implementation MacGamepadReader {
    unsigned _slot;
    GCController *_claimed;
    BOOL _lostOne;      /* had a pad that went away: take only a new one */
}

- (instancetype)initWithSlot:(unsigned)slot {
    if ((self = [super init])) {
        _slot = slot;
        NSNotificationCenter *nc = NSNotificationCenter.defaultCenter;
        [nc addObserver:self selector:@selector(controllersChanged:)
                   name:GCControllerDidConnectNotification object:nil];
        [nc addObserver:self selector:@selector(controllersChanged:)
                   name:GCControllerDidDisconnectNotification object:nil];
        [self claimIfFree];
    }
    return self;
}

/* The pads other copies read are still connected, so after losing its own a
 * copy waits for one that connects afterwards instead of counting again:
 * counting would hand it a pad another copy already reads. */
- (void)controllersChanged:(NSNotification *)note {
    GCController *changed = note.object;
    BOOL connected = [note.name isEqualToString:GCControllerDidConnectNotification];
    if (!connected && changed == _claimed) {
        fprintf(stderr, "PORT_NOTE gamepad: \"%s\" disconnected; waiting for a pad to connect\n",
                _claimed.vendorName.UTF8String ?: "?");
        [self releaseClaimed];
        _lostOne = YES;
    } else if (connected && _lostOne && !_claimed && changed.extendedGamepad) {
        [self claim:changed];
    } else {
        [self claimIfFree];
    }
}

- (void)claimIfFree {
    if (_claimed || _lostOne) return;
    NSArray<GCController *> *pads = [GCController.controllers filteredArrayUsingPredicate:
        [NSPredicate predicateWithBlock:^BOOL(GCController *c, NSDictionary *bindings) {
            (void)bindings;
            return c.extendedGamepad != nil;
        }]];
    if (pads.count >= _slot) [self claim:pads[_slot - 1]];
}

- (void)claim:(GCController *)controller {
    _claimed = controller;
    /* Lights the player number on pads that have one (Xbox, DualShock). */
    _claimed.playerIndex = (GCControllerPlayerIndex)((_slot - 1) % 4);
    fprintf(stderr, "PORT_NOTE gamepad: reading \"%s\" (%s) as pad %u\n",
            _claimed.vendorName.UTF8String ?: "?", _claimed.productCategory.UTF8String ?: "?", _slot);
    _claimed.extendedGamepad.valueChangedHandler = ^(GCExtendedGamepad *pad, GCControllerElement *element) {
        (void)element;
        push_state(pad);
    };
    push_state(_claimed.extendedGamepad);
}

- (void)releaseClaimed {
    _claimed.extendedGamepad.valueChangedHandler = nil;
    _claimed = nil;
    push_state(nil);    /* nothing held down once the pad is gone */
}
@end

static MacGamepadReader *g_reader;

void mac_gamepad_start(unsigned slot) {
    if (!slot || g_reader) return;
    /* The copy in the background must still see its own pad. */
    GCController.shouldMonitorBackgroundEvents = YES;
    g_reader = [[MacGamepadReader alloc] initWithSlot:slot];
    /* The system lists controllers a moment after start; the reader takes
     * pad `slot` when it shows up. */
    if (GCController.controllers.count < slot)
        fprintf(stderr, "PORT_NOTE gamepad: waiting for pad %u\n", slot);
}
