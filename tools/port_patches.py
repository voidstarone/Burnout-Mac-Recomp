#!/usr/bin/env python3
"""Port behaviour patches applied to a generated lift (idempotent).

Each patch changes what one lifted function does, behind a runtime switch, so
the original behaviour stays available. The game files are not modified.

  skip-online-login   0x005E9980 is the online module's handler for message
                      0x36 (payload: the online state to enter), which opens
                      the EA welcome + login dialogs at start-up. EA's servers
                      are gone, so the prompt can only be cancelled. With the
                      patch the handler takes over the requested state as the
                      original does ([obj+0xD0]) and then reports the result
                      the login screen's "cancel" reports (0x005D2C7B calls
                      0x005E9EC0(0,0,0) with EDI = the online object), so the
                      front end continues exactly as after cancel, without any
                      dialog and without the "go online" advert that follows a
                      cancel on the login screen.
                      Runtime switch: PORT_ONLINE_LOGIN=1 restores the prompt.

  sim-rate            0x00519F07 loads the game's frame period (1/60 s, .rdata
                      0x00A5D36C) into the main object (+0x9F7308). The frame
                      limiter (0x0083A140) and the simulation's step (time
                      scale +0x9F730C x period, read in the tick path 0x00536600,
                      0x0051E200, 0x0051BB10) derive from it; the game runs one
                      tick per frame (0x0051B180, count fixed to 1 at 0x0051A06F).
                      With PORT_SIM_HZ=120 it loads 1/120 (the game's own
                      constant at 0x00A5B910) instead.

  own-dlc-car-packs   The paid DLC cars (store packs 23..37: Legendary, Toy
  dlc-cars-on-licence and Boost Special cars) are owned once the profile holds
                      the Burnout License, and from then on; see
                      runtime/port_dlc.h. dlc-cars-on-licence makes the game
                      award them right after the rank-up.
                      Runtime switch: PORT_DLC_CARS=always owns them from the
                      start, PORT_DLC_CARS=0 restores the game's own ownership.

  realtime-ticks      The frame's simulation tick count ([main+0x9F6E68], read
                      by the tick loop 0x0051B180; always 1 in the game) is
                      the number of tick periods of wall time since the last
                      frame, 1 to 4: below 60 fps the world keeps real-time
                      speed instead of slowing down. Off unless
                      PORT_REALTIME_TICKS=1; see runtime/port_realtime.c.

  music-off           The profile's music volume is 0 when it loads (the
                      other audio settings load as saved); the menu can raise
                      it again. Off unless PORT_MUSIC_OFF=1 (--music-off).

  tips-off            The profile's "Tips" option (the radio DJ) is off when
                      it loads; the options menu can turn it on again. Off
                      unless PORT_TIPS_OFF=1 (--tips-off). Same patch site as
                      music-off.

  clear-music         The music is never muffled. Each music voice (vtable
                      0x00AA1CD0, voice spec MusicFiltVoiceSpec) has a
                      low-pass filter whose cutoff 0x0072D800 hands to the
                      mixer from voice+0x54 (at least 300 Hz). The music
                      update 0x0072EAD0 sets it to 96000 Hz (open), or in
                      play to min(mixer value 8, owner+0x60), which muffles
                      the music behind some cars. With the patch the cutoff
                      stays 96000 Hz. Off unless PORT_MUSIC_CLEAR=1
                      (--clear-music).

  no-paint-shops      Paint shops leave the car's colour as it is. Driving
                      through a drive-through runs 0x004FC940 (type 4 =
                      PaintShop); its paint-shop case 0x004FCE83 repaints
                      only when 0x004EC460 (stdcall (game), only caller
                      0x004FCE91; no for car PBTHM01 alone) says yes. With
                      the patch it says no, so the case leaves before the
                      new colour, the respray message, the colour's write to
                      the car record ([game+0x22E08]+8/+9) and the save
                      message. Gas stations, auto repair, junkyards and
                      "found" progress are untouched. Off unless
                      PORT_NO_PAINT_SHOPS=1 (--no-paint-shops).

  keep-speed-drive-throughs
                      Gas stations, auto repair and paint shops leave the
                      car's position and speed as they are. Their effect
                      (0x004FC940 cases 2-4) and, 0.9 s later, the
                      drive-through loop (0x004FBF12) post message 7 through
                      0x004FD1A0 with "place the car" set; the vehicle
                      handler 0x00486EED then asks 0x0048E5F0 (from
                      0x0048716A) to put the car on the drive-through's axis
                      at 60 mph, and later where it is at max(60 mph,
                      min(entry speed, the slot's cap)). With the patch that
                      one call is left out, as the game does when a placement
                      is already pending; refill, repair, paint and the
                      camera are untouched. Off unless
                      PORT_KEEP_SPEED_DRIVE_THROUGHS=1
                      (--keep-speed-drive-throughs).

  no-drive-through-slowmo
                      Gas stations, auto repair and paint shops play no slow
                      motion and no camera cut. 0x004FD1A0 (called only by
                      their effect cases and, 0.9 s later, the drive-through
                      loop 0x004FBF12) sets the frame's time request (output
                      +0x402C |= 4, +0x4030 = 0.526 going in, 1.0 coming
                      out; 0x0051C620 and 0x0083A020 turn it into the
                      simulation clock's rate) and posts message 7 (camera
                      cut, car placement). With the patch both calls return
                      at once, which the game itself does when its caller's
                      flag ([game+0x19C8]+0xAC) is set; refill, repair and
                      paint are untouched. This also keeps the car's speed.
                      The drive-through's effect message (0x005170D0 gas
                      0x6E, 0x00517120 repair 0x6B, 0x00517170 paint 0x6C;
                      ecx = payload) carries a camera byte (+0x80, +0x84,
                      +0x88) that 0x00422880 turns into the renderer's
                      drive-through camera (+0x227B0); it is cleared first,
                      as the game sends it when that flag is set.
                      Off unless PORT_NO_DRIVE_THROUGH_SLOWMO=1
                      (--no-drive-through-slowmo).

  traffic-density     More or less traffic. 0x0074A6E0 (ecx = traffic
                      system, eax = obj) turns the frame's density
                      (obj+0x13AB4, from 0x00511BF0) into the spawner's
                      (+0x70D94, +0x70DA4), capped at 0.7 - 0.4 * (N - 9) / 63
                      for N traffic models (+0x3EA10) unless +0x70D67 is set.
                      With the patch runtime/port_traffic.c does the same and
                      multiplies the result by PORT_TRAFFIC_PERCENT / 100
                      (0..1000, --traffic). Cars come from a 400-slot pool
                      that is checked for empty. Off at 100 (default).

  traffic-nearby      The pool's cars go to the roads near the player. On
                      entry to 0x0074AF50 (fill a road section) and 0x00749A00
                      (time to a lane's next car), the only callers of the
                      per-lane car count 0x0074A7C0, the spawn density
                      +0x70DA4 is the game's times 2 for a section within
                      100 m of the player, 0.25 from 250 m, linear between;
                      the spawn pass 0x0074A880 notes the player position.
                      See runtime/port_traffic_nearby.h. Off unless
                      PORT_TRAFFIC_NEARBY=1 (--traffic-nearby).

  traffic-close       Free-roam lanes near the player are topped up to the
                      section fill's density, behind the camera. On entry to
                      0x0074C090 (right after the frame's spawn pass), every
                      0.25 s, runtime/port_traffic_close.c adds up to 6 cars
                      (0x0074BCC0 for the type, 0x0074BA00 to add) on lanes
                      of active sections, at points 30-200 m from the camera
                      (traffic+0x71D50) and at least 8 m behind its plane
                      (view direction +0x71D40), with 15 m of room on the
                      lane, while more than 40 pool slots are free. See
                      runtime/port_traffic_close.h. Off unless
                      PORT_TRAFFIC_CLOSE=1 (--traffic-close).

  no-lag-kick         The session host does not kick players for a poor
                      connection (kick reason 4, 0x00800F40 called from
                      0x00655FEF). Runtime switch: PORT_LAG_KICK=1 restores it.

  no-link-timeout     A DirtySDK game connection whose link is up is not
                      dropped when nothing arrived from that player for the
                      time limit (15 s; 0x0085B680 called from 0x0085C443).
                      On when the online server is on this machine
                      (split screen); PORT_LINK_TIMEOUT=1 keeps the limit,
                      PORT_LINK_TIMEOUT=0 drops it for any server.

Usage: tools/port_patches.py <generated lift dir>
"""
import re, sys
from pathlib import Path

def _msg_spy(va):
    return ('    { static int spy = -1;   /* port patch msg-spy-%08X (tools/port_patches.py, diagnostics) */\n'
            '      if (spy < 0) spy = getenv("PORT_MSG_SPY") != 0;\n'
            '      if (spy) fprintf(stderr, "PORT_MSG 0x%08X id=0x%%X w0=0x%%X w2=0x%%X w3=0x%%X caller=0x%%08X\\n",\n'
            '                       MEM32(g_edx + 4u), MEM32(g_edx), MEM32(g_edx + 8u), MEM32(g_edx + 12u), MEM32(g_esp));\n'
            '      { const char *drop = getenv("PORT_MSG_DROP"); char key[16];   /* diagnostics: drop posts from these callers */\n'
            '        snprintf(key, sizeof key, "%%08X", MEM32(g_esp));\n'
            '        if (drop && strstr(drop, key)) { fprintf(stderr, "PORT_MSG dropped (caller %%s)\\n", key); g_next = MEM32(g_esp); g_esp += 4; return; } } }\n') % (va, va)

PATCHES = [
    # grant-added-vehicles: 0x0050C280(game) awards the vehicles of owned DLC
    # packs through 0x00508040(game, id_lo, id_hi, state) (stdcall, ret 0x10;
    # the ownership list is game+0x170: count +0x2A0, 24-byte records from
    # +0x2B8). Vehicles added by the port-mods overlay are not sold anywhere
    # in the Ultimate Box; the Remastered has them in the junkyard from the
    # start. The patch gives exactly the ids listed by the overlay
    # (port_added_vehicles) that are not owned yet, with state 0 as the game's
    # own grants (0x0050C073), then runs the original routine.
    # The junkyard tab of each category loads one icon library: the table at
    # 0x00B2F17C pairs (component index, 4) per category bit (Paradise 137,
    # Bike 138, Community 137, Toy 139, Iconic 140, Boost 141; names at
    # 0x00FB7E18). The cop cars live in the Community tab; it gets slot 141
    # (B5BoostCarIcons, whose tab needs an unowned DLC pack), and the overlay
    # puts the remaster's complete cop icon library there.
    ('grant-added-vehicles', 0x0050C280,
     '    { extern int port_added_vehicles(const uint32_t **ids);   /* port patch grant-added-vehicles (tools/port_patches.py) */\n'
     '      extern int port_guest_stdcall(uint32_t va, const uint32_t *args, uint32_t count, uint32_t *result);\n'
     '      const uint32_t *ids; int n = port_added_vehicles(&ids);\n'
     '      if (n > 0) {\n'
     '          MEM32(0x00B2F18Cu) = 141u;   /* community tab (cop cars): icon library slot 141, B5BoostCarIcons, whose overlay holds the cop icons */\n'
     '          uint32_t game = MEM32(g_esp + 4u), own = game + 0x170u, saved[8] = { g_eax, g_ebx, g_ecx, g_edx, g_esi, g_edi, g_ebp, g_esp };\n'
     '          for (int i = 0; i < n; i++) {\n'
     '              uint32_t lo = ids[2 * i], hi = ids[2 * i + 1], cnt = MEM32(own + 0x2A0u), have = 0;\n'
     '              for (uint32_t k = 0; k < cnt && k < 0x200u; k++)\n'
     '                  if (MEM32(own + 0x2B8u + 24u * k) == lo && MEM32(own + 0x2BCu + 24u * k) == hi) { have = 1; break; }\n'
     '              if (!have) { uint32_t args[4] = { game, lo, hi, 0 }, r = 0; port_guest_stdcall(0x00508040u, args, 4, &r);\n'
     '                           if (r) MEM8(r + 10u) = 1; }   /* announced: no unlock showcase, like the linked grants at 0x005081EF */\n'
     '          }\n'
     '          g_eax = saved[0]; g_ebx = saved[1]; g_ecx = saved[2]; g_edx = saved[3]; g_esi = saved[4]; g_edi = saved[5]; g_ebp = saved[6]; g_esp = saved[7];\n'
     '      } }\n'),
    # own-dlc-car-packs: the owned byte per store pack lives at 0x0100EFB4;
    # packs 23..37 are the 15 paid DLC cars (runtime/port_dlc.h). EA's store
    # is gone, so once the profile (stack argument) holds the Burnout License
    # the port marks them owned at the entry of the grant routine 0x0050C280,
    # which then awards the cars itself. Listed after grant-added-vehicles so
    # it runs first (each patch goes in at the top, and re-applying
    # grant-added-vehicles strips both before this one is added again).
    # PORT_DLC_CARS=always owns them from the start, 0 turns it off.
    ('own-dlc-car-packs', 0x0050C280,
     '    { extern void port_dlc_own_car_packs(uint32_t game); port_dlc_own_car_packs(MEM32(g_esp + 4u)); }   /* port patch own-dlc-car-packs (tools/port_patches.py) */\n'),
    # dlc-cars-on-licence: the rank-up routine 0x005085C0 stores the new
    # licence rank (game+0x210) and calls 0x0050BE90 with the game in ESI. On
    # reaching the Burnout License the port bumps the entitlement counter
    # 0x0100F010, so the game's next update runs 0x0050C280 (above).
    ('dlc-cars-on-licence', 0x0050BE90,
     '    { extern void port_dlc_licence_changed(uint32_t game); port_dlc_licence_changed(g_esi); }   /* port patch dlc-cars-on-licence (tools/port_patches.py) */\n'),
    # added-vehicles-no-pack: 0x006FC030(ecx = vehicle list entry) returns the
    # store pack a car belongs to (index into 0x0100EFB4); every Paradise car
    # that is not one of 15 listed DLC cars maps to 0x16 ("Time Savers"), and
    # the junkyard (0x005E5650) sends a special-category car of an unowned pack
    # to the store. The overlay's added cars belong to no pack (0x26), as the
    # game reports for every car outside the Paradise/Bike categories.
    ('added-vehicles-no-pack', 0x006FC030,
     '    { extern int port_is_added_vehicle(uint32_t lo, uint32_t hi);   /* port patch added-vehicles-no-pack (tools/port_patches.py) */\n'
     '      if (port_is_added_vehicle(MEM32(g_ecx), MEM32(g_ecx + 4u))) { g_eax = 0x26u; g_next = MEM32(g_esp); g_esp += 4; return; } }\n'),
    # no-lag-kick: 0x00800F40(persona, reason) (stdcall, ret 8) is the session
    # host's kick (gset KICK=/KICK_REASON=). The only caller with reason 4 is
    # the host's periodic player check 0x00655F00 (call at 0x00655FEF): every
    # few seconds it kicks a player whose flag player+0xD40 is set, which the
    # game sets when too little of that player's traffic arrives. Several
    # copies on one machine (docs/SPLIT-SCREEN.md) lose players to it while
    # their links stay connected. The patch leaves reason-4 kicks out; the
    # other kicks (reason 3: never connected) stay.
    # Runtime switch: PORT_LAG_KICK=1 restores them.
    # realtime-ticks: runtime/port_realtime.c. 0x0051B180 (eax = main
    # object) runs [eax+0x9F6E68] simulation ticks; set the count first.
    ('realtime-ticks', 0x0051B180,
     '    { extern int port_realtime_ticks_enabled, port_sim_hz; extern uint32_t port_realtime_ticks(int hz);   /* port patch realtime-ticks (tools/port_patches.py) */\n'
     '      if (port_realtime_ticks_enabled) MEM32(g_eax + 0x9F6E68u) = port_realtime_ticks(port_sim_hz); }\n'),
    # music-off, tips-off: 0x0062ADF0 (edi = profile) checks a profile
    # just loaded (called from 0x00629A0B), falling back to defaults for
    # values out of range, before the game takes its settings from it (the
    # settings messages written by 0x0062AEE0: 0x1F0 music +0x7360 and
    # effects +0x7364, 0-10; 0x1FD Tips, byte +0x7371, 1 = on, the default
    # set at 0x0062B6AE). The options menu only copies these (0x0062AC90,
    # 0x00633740), so the patch sets the profile itself: music 0, tips off.
    # Split-screen players 2+ start with music off and with tips off, which
    # quiets the radio DJ whose voice otherwise comes from every copy. The
    # options menu can turn them back on; the next start turns them off again.
    ('music-off', 0x0062ADF0,
     '    { extern int port_music_off, port_tips_off;   /* port patch music-off, tips-off (tools/port_patches.py) */\n'
     '      if (port_music_off) MEM32(g_edi + 0x7360u) = 0u;\n'
     '      if (port_tips_off) MEM8(g_edi + 0x7371u) = 0u; }\n'),
    # clear-music: 0x0072D800 (ecx = music voice; vtable 0x00AA1CD0 slot 7)
    # sends the voice's values to its MusicFiltVoiceSpec voice; +0x54 is the
    # low-pass cutoff in Hz. The music update 0x0072EAD0 writes 96000 for
    # "no filter" and, when [[owner+0x28]+0x4CA4]+0x14B80 is 1, the lower of
    # mixer value 8 (0x00986ED0) and owner+0x60 for the two music streams.
    ('clear-music', 0x0072D800,
     '    { extern int port_music_clear;   /* port patch clear-music (tools/port_patches.py) */\n'
     '      if (port_music_clear) MEM32(g_ecx + 0x54u) = 0x47BB8000u; }   /* 96000.0f */\n'),
    # no-paint-shops: 0x004EC460 (stdcall (game), retl $4, al = may the
    # paint shop repaint this car) is called only by the paint-shop case
    # 0x004FCE83 of the drive-through effect 0x004FC940; al = 0 makes that
    # case leave at 0x004FD171 without repainting, as it does for PBTHM01.
    ('no-paint-shops', 0x004EC460,
     '    { extern int port_paint_shop_skips(void);   /* port patch no-paint-shops (tools/port_patches.py) */\n'
     '      if (port_paint_shop_skips()) { g_eax = 0; g_next = MEM32(g_esp); g_esp += 8; return; } }\n'),
    # keep-speed-drive-throughs: 0x0048E5F0 (eax = vehicle, ecx = position,
    # stack: direction, speed; retl $8) records a car placement; from
    # 0x0048716A it is the drive-through's (message 7 with +0x2C set, sent
    # only by 0x004FD1A0). Left out there, the car keeps its speed and line.
    ('keep-speed-drive-throughs', 0x0048E5F0,
     '    { extern int port_drive_through_keeps_speed(uint32_t return_va);   /* port patch keep-speed-drive-throughs (tools/port_patches.py) */\n'
     '      if (port_drive_through_keeps_speed(MEM32(g_esp))) { g_next = MEM32(g_esp); g_esp += 12; return; } }\n'),
    # no-drive-through-slowmo: 0x004FD1A0 (ecx = frame time request, eax =
    # drive-through slot, esi = message queue; stack: begin/end byte, speed;
    # retl $8) asks for the drive-through's slow motion and posts message 7.
    ('no-drive-through-slowmo', 0x004FD1A0,
     '    { extern int port_drive_through_skips_slowmo(void);   /* port patch no-drive-through-slowmo (tools/port_patches.py) */\n'
     '      if (port_drive_through_skips_slowmo()) { g_next = MEM32(g_esp); g_esp += 12; return; } }\n'),
    # no-drive-through-slowmo, camera: the effect-message posters (ecx =
    # payload, only callers in 0x004FC940) clear its camera byte, then run.
    *[(name, va,
       '    { extern void port_drive_through_fx_no_camera(uint32_t va, uint32_t payload);   /* port patch %s (tools/port_patches.py) */\n'
       '      port_drive_through_fx_no_camera(0x%08Xu, g_ecx); }\n' % (name, va))
      for name, va in (('no-drive-through-camera-gas', 0x005170D0),
                       ('no-drive-through-camera-repair', 0x00517120),
                       ('no-drive-through-camera-paint', 0x00517170))],
    # traffic-density: runtime/port_traffic.h. 0x0074A6E0 (only caller
    # 0x00742DD5; ecx = traffic system, eax = obj; plain ret, result in
    # memory only) is replaced when PORT_TRAFFIC_PERCENT is not 100.
    ('traffic-density', 0x0074A6E0,
     '    { extern int port_traffic_replaces_density(void); extern void port_traffic_set_density(uint32_t traffic, uint32_t source);   /* port patch traffic-density (tools/port_patches.py) */\n'
     '      if (port_traffic_replaces_density()) { port_traffic_set_density(g_ecx, g_eax); g_next = MEM32(g_esp); g_esp += 4; return; } }\n'),
    # traffic-nearby: runtime/port_traffic_nearby.h. 0x0074A880 (edi =
    # traffic system, [esp+8] = world) is the frame's spawn pass; 0x0074AF50
    # (stdcall: traffic, section index, world) and 0x00749A00 (esi = traffic,
    # edx = section index) spawn on one section; 0x0074BA00 adds a car (log
    # only). All of them then run as usual.
    ('traffic-nearby-frame', 0x0074A880,
     '    { extern int port_traffic_nearby_watches(void); extern void port_traffic_nearby_frame(uint32_t traffic, uint32_t world);   /* port patch traffic-nearby-frame (tools/port_patches.py) */\n'
     '      if (port_traffic_nearby_watches()) port_traffic_nearby_frame(g_edi, MEM32(g_esp + 8u)); }\n'),
    ('traffic-nearby-fill', 0x0074AF50,
     '    { extern int port_traffic_nearby_enabled(void); extern void port_traffic_nearby_section(uint32_t traffic, uint32_t section_index);   /* port patch traffic-nearby-fill (tools/port_patches.py) */\n'
     '      if (port_traffic_nearby_enabled()) port_traffic_nearby_section(MEM32(g_esp + 4u), MEM32(g_esp + 8u)); }\n'),
    ('traffic-nearby-lane', 0x00749A00,
     '    { extern int port_traffic_nearby_watches(void), port_traffic_nearby_enabled(void);   /* port patch traffic-nearby-lane (tools/port_patches.py) */\n'
     '      extern void port_traffic_nearby_lane_timer(uint32_t return_va), port_traffic_nearby_section(uint32_t traffic, uint32_t section_index);\n'
     '      if (port_traffic_nearby_watches()) port_traffic_nearby_lane_timer(MEM32(g_esp));\n'
     '      if (port_traffic_nearby_enabled()) port_traffic_nearby_section(g_esi, g_edx); }\n'),
    # traffic-removed: 0x00749C50 removes one car; the log counts its callers.
    ('traffic-removed', 0x00749C50,
     '    { extern int port_traffic_logging(void); extern void port_traffic_car_removed(uint32_t return_va);   /* port patch traffic-removed (tools/port_patches.py) */\n'
     '      extern int port_traffic_close_enabled(void); extern void port_traffic_close_car_removed(uint32_t traffic, uint32_t slot);\n'
     '      if (port_traffic_logging()) { port_traffic_car_removed(MEM32(g_esp));\n'
     '          if (port_traffic_close_enabled()) port_traffic_close_car_removed(g_eax, MEM32(g_esp + 4u)); } }\n'),
    # traffic-close: runtime/port_traffic_close.h. 0x0074C090 (stdcall
    # (traffic), only caller 0x00748DAA, esi = world) runs right after the
    # frame's spawn pass; the patch adds cars behind the camera and leaves
    # every register as it was, then the original runs.
    ('traffic-close', 0x0074C090,
     '    { extern int port_traffic_close_enabled(void); extern void port_traffic_close_frame(uint32_t traffic, uint32_t world);   /* port patch traffic-close (tools/port_patches.py) */\n'
     '      if (port_traffic_close_enabled()) port_traffic_close_frame(MEM32(g_esp + 4u), g_esi); }\n'),
    # traffic-nearby-add: 0x0074BA00 adds one car; the log counts its callers.
    ('traffic-nearby-add', 0x0074BA00,
     '    { extern int port_traffic_nearby_watches(void); extern void port_traffic_nearby_add_car(uint32_t return_va);   /* port patch traffic-nearby-add (tools/port_patches.py) */\n'
     '      if (port_traffic_nearby_watches()) port_traffic_nearby_add_car(MEM32(g_esp)); }\n'),
    # no-link-timeout: the connection update (0x0085C2xx..0x0085C46F) drops a
    # connected player through 0x0085B680 (cdecl; esi = connection) at
    # 0x0085C443 when the game link (connection +0xA8) is down (link +0x81 = 0)
    # or no packet arrived for connection-limit [+0x168] ms (default 15000,
    # control 'time'). port_link_timeout_keeps (runtime/static_entry.c) logs
    # which, and keeps the connection when the link is up. The drop fires the session's event 6, which marks the
    # player for kick reason 4. Split-screen copies on one machine lose all
    # traffic between two players for 10-30 s at a time (cause not yet
    # known), so with a local server only the silence limit is left out.
    ('no-link-timeout', 0x0085B680,
     '    { extern int port_link_timeout_keeps(void);   /* port patch no-link-timeout (tools/port_patches.py) */\n'
     '      if (MEM32(g_esp) == 0x0085C448u && port_link_timeout_keeps()) { g_next = MEM32(g_esp); g_esp += 4; return; } }\n'),
    ('no-lag-kick', 0x00800F40,
     '    { extern int port_no_lag_kick;   /* port patch no-lag-kick (tools/port_patches.py) */\n'
     '      if (port_no_lag_kick && MEM32(g_esp + 8u) == 4u) { g_next = MEM32(g_esp); g_esp += 12; return; } }\n'),
    ('msg-spy-005B0200', 0x005B0200, _msg_spy(0x005B0200)),
    ('msg-spy-005D6130', 0x005D6130, _msg_spy(0x005D6130)),
    # online-ssl-takeover: 0x00868A40 is DirtySDK ProtoSSLConnect (state in
    # ESI, iSecure in EAX, address string at [esp+4], address at [esp+8], port
    # at [esp+12]); with iSecure = 0 the reset helper 0x00867220 frees the SSL
    # state and the connection is plain TCP. The game's SSL is SSL 3.0 with
    # RC4 only, so for our own server the port carries the connection instead
    # (runtime/port_online.h, docs/ONLINE-SECURITY.md rule 3).
    ('online-ssl-takeover', 0x00868A40,
     '    { extern int port_online_takes_over_ssl(const char *address); extern uint8_t *port_flat_base(void);   /* port patch online-ssl-takeover (tools/port_patches.py) */\n'
     '      uint32_t address = MEM32(g_esp + 4u);\n'
     '      if (g_eax && address && port_online_takes_over_ssl((const char *)port_flat_base() + address)) g_eax = 0; }\n'),
    ('skip-online-login', 0x005E9980,
     '    { extern int port_skip_online_login, port_skip_online_args, port_skip_online_keep;   /* port patch skip-online-login (tools/port_patches.py) */\n'
     '      extern int port_guest_stdcall(uint32_t va, const uint32_t *args, uint32_t count, uint32_t *result);\n'
     '      if (port_skip_online_login) {\n'
     '          uint32_t self = g_esi, saved_edi = g_edi, args[3] = { port_skip_online_args & 0xFFu, (port_skip_online_args >> 8) & 0xFFu, (port_skip_online_args >> 16) & 0xFFu }, result = 0;\n'
     '          if (!port_skip_online_keep) MEM32(self + 0xD0u) = MEM32(g_edi);   /* the requested online state, as 0x005E99BF does */\n'
     '          g_edi = self;                                 /* 0x005E9EC0 takes the object in EDI */\n'
     '          port_guest_stdcall(0x005E9EC0u, args, 3, &result);\n'
     '          g_edi = saved_edi;\n'
     '          g_next = MEM32(g_esp); g_esp += 4; return;  /* ret */\n'
     '      } }\n'),
]

# One lifted instruction replaced: (name, instruction VA, text of the original
# statement, replacement statement). The line is found by its "/* 0x<VA>:"
# comment and must contain the original text.
LINE_PATCHES = [
    # skip-online-error: 0x005EC0F0 is the online module's "connection failed"
    # state handler (state table 0x00A978F8). Its first call, 0x005D2490, opens
    # the "Connection Problem / server not available" dialog (the text lookup
    # 0x005D43F0 was traced to this call with a read watchpoint on the
    # message's string-table key 0x5CA95B32). EA's servers are gone. Leaving the
    # call out stalls the front end (it waits for the dialog's OK), so the
    # dialog opens and the port confirms it at once (port_auto_confirm).
    ('skip-online-error', 0x005EC0FC,
     'RECOMP_CALL_R(0x005EC101u, sub_005D2490);',
     '{ extern int port_skip_online_error, port_auto_confirm_frames;   /* port patch skip-online-error (tools/port_patches.py) */\n'
     '      extern void port_debug_hit(uint32_t guest, volatile void *host); extern uint8_t *port_flat_base(void);\n'
     '      if (getenv("PORT_WATCH_ONLINE_UI")) port_debug_hit(esi + 0x23160u, port_flat_base() + esi + 0x23160u);\n'
     '      extern void port_auto_confirm(unsigned frames);\n'
     '      RECOMP_CALL_R(0x005EC101u, sub_005D2490);\n'
     '      if (port_skip_online_error) port_auto_confirm(port_auto_confirm_frames); }'),
    ('sim-rate', 0x00519F07,
     '_xmm[2].u64[0] = MEM32(0xA5D36C);',
     '{ extern int port_sim_hz;   /* port patch sim-rate (tools/port_patches.py) */\n'
     '      _xmm[2].u64[0] = port_sim_hz == 120 ? MEM32(0xA5B910) : MEM32(0xA5D36C); }'),
]

def apply_line_patches(gen):
    for name, va, original, replacement in LINE_PATCHES:
        tag = f'/* 0x{va:08X}:'
        files = [p for p in gen.glob('recomp_*.c') if tag in p.read_text()]
        if len(files) != 1:
            raise SystemExit(f'{name}: instruction 0x{va:08X} found in {len(files)} files')
        lines = files[0].read_text().split('\n')
        idx = [i for i, l in enumerate(lines) if tag in l]
        if len(idx) != 1:
            raise SystemExit(f'{name}: instruction 0x{va:08X} on {len(idx)} lines')
        line = lines[idx[0]]
        before = '\n'.join(lines[max(0, idx[0] - 8):idx[0]])   # multi-line replacements end on the tagged line
        if f'port patch {name}' in line or f'port patch {name}' in before:
            print(f'{name}: already applied in {files[0].name}')
            continue
        if original not in line:
            raise SystemExit(f'{name}: 0x{va:08X} does not contain {original!r}')
        lines[idx[0]] = line.replace(original, replacement, 1)
        files[0].write_text('\n'.join(lines))
        print(f'{name}: applied to 0x{va:08X} in {files[0].name}')

def main():
    gen = Path(sys.argv[1])
    apply_line_patches(gen)
    for name, va, code in PATCHES:
        head = f'void sub_{va:08X}(void) {{\n'
        files = [p for p in gen.glob('recomp_*.c') if head in p.read_text()]
        if len(files) != 1:
            raise SystemExit(f'{name}: sub_{va:08X} found in {len(files)} files')
        text = files[0].read_text()
        if f'port patch {name}' in text:
            # replace an older version of the same patch
            start = text.index(head) + len(head)
            end = text.index('    int _fpu_cmp', start) if '    int _fpu_cmp' in text[start:start + 4000] else None
            if end is None: raise SystemExit(f'{name}: cannot locate the applied patch')
            text = text[:start] + text[end:]
        files[0].write_text(text.replace(head, head + code, 1))
        print(f'{name}: applied to sub_{va:08X} in {files[0].name}')

if __name__ == '__main__':
    main()
