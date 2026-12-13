#!/usr/bin/env python3
"""macOS (arm64) build of the lazy-JIT image + AppKit host (out/macos/burnout-mac):
runtime guest layer + D3D9/D3DX/DirectSound thunks + macOS audio/input glue,
linked with libubjit.a (Cranelift lazy JIT, cargo-built for aarch64-apple-darwin).

  build-macos-lib.py --dxvk-include DIR --jit-lib LIB [--out DIR] [-j N]
"""
import argparse, os, re, subprocess, sys, time
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'tools'))
import sources as s                                              # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument('--dxvk-include', type=Path, required=True,
                help='DXVK source include/ directory (patched v3.1.1 tree)')
ap.add_argument('--jit-lib', type=Path, required=True, help='Path to libubjit.a')
ap.add_argument('--vkd3d', type=Path, default=ROOT / 'third_party' / 'vkd3d',
                help='vkd3d 1.19 tree built by macos/build-vkd3d-macos.sh (HLSL compiler)')
ap.add_argument('--out', type=Path, default=ROOT / 'out' / 'macos')
ap.add_argument('-j', type=int, default=os.cpu_count() or 8)
args = ap.parse_args()

CC, CXX = 'cc', 'c++'
OUT = args.out.resolve()
(OUT / 'obj').mkdir(parents=True, exist_ok=True)
INC = ['-I', str(ROOT / 'runtime/recomp_override'), '-I', str(ROOT / 'runtime'),
       '-I', str(ROOT / 'android/jni'), '-I', str(s.RECOMP32)]
DX = args.dxvk_include.resolve()
CXX_INC = ['-I', str(DX / 'native/windows'), '-I', str(DX / 'native'),
           '-I', str(DX / 'native/directx'), '-I', str(ROOT / 'runtime'),
           '-I', str(ROOT / 'android/jni')]

runtime = [ROOT / 'runtime' / x for x in s.RUNTIME]
runtime += [ROOT / 'runtime' / n for n in s.OWN if n != 'static_host_main.c']
runtime += [ROOT / 'runtime' / n for n in s.HOST_EXTRA]
runtime += [ROOT / 'macos' / 'mac_audio_out.c', ROOT / 'macos' / 'mac_compat.c']
cxx = [ROOT / 'runtime' / n for n in s.CXX]
# On-device HLSL compiler for D3DXCompileShader; without it every shader has to
# be in the shader cache already.
VKD3D_LIB = args.vkd3d.resolve() / 'build-macos' / '.libs' / 'libvkd3d-shader.a'
CXX_DEFS, EXTRA_LIBS = [], []
if VKD3D_LIB.exists():
    CXX_INC += ['-I', str(args.vkd3d.resolve() / 'include')]
    CXX_DEFS.append('-DPORT_VKD3D_SHADER')
    EXTRA_LIBS.append(str(VKD3D_LIB))
else:
    print(f'NOTE no {VKD3D_LIB}: run macos/build-vkd3d-macos.sh for run-time shader compilation', flush=True)
host = ROOT / 'macos' / 'mac_host.m'
# arm64 macOS reserves 0x10_0000_0000..0x70_0000_0000 (GPU carveout), which
# covers the Android guest base; the lazy JIT takes the base as an argument.
MAC_MEM_BASE = 'RECOMP_MEM_BASE=0x8000000000ull'
defs = ['-D' + (MAC_MEM_BASE if d.startswith('RECOMP_MEM_BASE=') else d) for d in s.DEFINES]
defs += ['-DPORT_LAZY_JIT']
# -ffile-prefix-map: no build-machine paths (__FILE__, debug info) in the binary.
COMMON = ['-fno-strict-aliasing', '-w', f'-ffile-prefix-map={ROOT}=.']
COMPAT = ['-include', str(ROOT / 'macos' / 'port_macos_compat.h')]
srcs = runtime + cxx


def depfile_inputs(depfile):
    """The files a -MMD dependency file lists, or None when it is missing or unreadable."""
    try:
        text = depfile.read_text().replace('\\\n', ' ')
    except OSError:
        return None
    _, _, inputs = text.partition(': ')
    return [Path(name.replace('\\ ', ' ')) for name in re.split(r'(?<!\\) +', inputs.strip()) if name]


def up_to_date(obj, src):
    """The object is newer than its source and every header the compiler read."""
    inputs = depfile_inputs(obj.with_suffix('.d'))
    if not obj.exists() or inputs is None:
        return False
    built = obj.stat().st_mtime
    return all(path.exists() and path.stat().st_mtime < built for path in [src, *inputs])


def one(src):
    obj = OUT / 'obj' / (src.stem + '.o')
    if up_to_date(obj, src):
        return 0, obj, ''
    depend = ['-MMD', '-MF', str(obj.with_suffix('.d'))]
    if src.suffix == '.cpp':
        cmd = [CXX, '-O2', '-std=c++17', *COMMON, *CXX_INC, *CXX_DEFS, *depend, '-c', str(src), '-o', str(obj)]
    else:
        # macOS stat: st_atim/st_mtim/st_ctim -> Darwin st_*timespec members.
        STAT_COMPAT = ['-Dst_atim=st_atimespec', '-Dst_mtim=st_mtimespec',
                       '-Dst_ctim=st_ctimespec']
        # mac_compat.c provides the shims; force-including its header into it
        # would recurse (pthread_cond_init macro).
        extra = [] if src.name == 'mac_compat.c' else COMPAT
        cmd = [CC, '-O2', '-std=gnu11', *COMMON, *extra, *STAT_COMPAT, *INC, *defs, *depend,
               '-c', str(src), '-o', str(obj)]
    r = subprocess.run(cmd, capture_output=True, text=True)
    return (0, obj, '') if r.returncode == 0 else (1, obj, r.stderr[-1500:])


t = time.time(); objs = []; bad = []; n = 0
print(f'compiling {len(srcs)} TUs for macOS arm64 (lazy-jit)', flush=True)
with ThreadPoolExecutor(args.j) as pool:
    for rc, obj, err in pool.map(one, srcs):
        n += 1; objs.append(obj)
        if rc:
            bad.append(obj.name)
            print('FAIL', obj.name, err[-700:], flush=True)
        if n % 50 == 0:
            print(f'{n}/{len(srcs)} {time.time() - t:.0f}s fails={len(bad)}', flush=True)
if bad:
    print('BUILD_FAILED', len(bad), bad[:10]); sys.exit(1)

host_obj = OUT / 'obj' / 'mac_host.o'
r = subprocess.run([CC, '-O2', '-std=gnu11', *COMMON, *INC, '-I', str(ROOT / 'macos'), '-c', str(host), '-o', str(host_obj)],
                   capture_output=True, text=True)
if r.returncode:
    print('FAIL mac_host.m', r.stderr[-1500:]); sys.exit(1)
camera_obj = OUT / 'obj' / 'mac_camera.o'
r = subprocess.run([CC, '-O2', '-fobjc-arc', '-std=gnu11', *COMMON, *INC,
                    '-c', str(ROOT / 'macos' / 'mac_camera.m'), '-o', str(camera_obj)],
                   capture_output=True, text=True)
if r.returncode:
    print('FAIL mac_camera.m', r.stderr[-1500:]); sys.exit(1)

window_obj = OUT / 'obj' / 'mac_game_window.o'
r = subprocess.run([CC, '-O2', '-fobjc-arc', '-std=gnu11', *COMMON, *INC,
                    '-c', str(ROOT / 'macos' / 'mac_game_window.m'), '-o', str(window_obj)],
                   capture_output=True, text=True)
if r.returncode:
    print('FAIL mac_game_window.m', r.stderr[-1500:]); sys.exit(1)

tunnel_obj = OUT / 'obj' / 'mac_tunnel.o'
r = subprocess.run([CC, '-O2', '-fobjc-arc', '-std=gnu11', *COMMON, *INC,
                    '-c', str(ROOT / 'macos' / 'mac_tunnel.m'), '-o', str(tunnel_obj)],
                   capture_output=True, text=True)
if r.returncode:
    print('FAIL mac_tunnel.m', r.stderr[-1500:]); sys.exit(1)

gamepad_obj = OUT / 'obj' / 'mac_gamepad.o'
r = subprocess.run([CC, '-O2', '-fobjc-arc', '-std=gnu11', *COMMON, *INC, '-I', str(ROOT / 'macos'),
                    '-c', str(ROOT / 'macos' / 'mac_gamepad.m'), '-o', str(gamepad_obj)],
                   capture_output=True, text=True)
if r.returncode:
    print('FAIL mac_gamepad.m', r.stderr[-1500:]); sys.exit(1)

game_mode_obj = OUT / 'obj' / 'mac_game_mode.o'
r = subprocess.run([CC, '-O2', '-std=gnu11', *COMMON, '-I', str(ROOT / 'macos'),
                    '-c', str(ROOT / 'macos' / 'mac_game_mode.c'), '-o', str(game_mode_obj)],
                   capture_output=True, text=True)
if r.returncode:
    print('FAIL mac_game_mode.c', r.stderr[-1500:]); sys.exit(1)

recomplauncher_obj = OUT / 'obj' / 'mac_recomplauncher.o'
r = subprocess.run([CC, '-O2', '-std=gnu11', *COMMON, '-I', str(ROOT / 'macos'),
                    '-c', str(ROOT / 'macos' / 'mac_recomplauncher.c'), '-o', str(recomplauncher_obj)],
                   capture_output=True, text=True)
if r.returncode:
    print('FAIL mac_recomplauncher.c', r.stderr[-1500:]); sys.exit(1)

# The launcher shown before the game (mac_launcher_window.m and its helpers).
launcher_objs = []
for name in ['mac_game_config', 'mac_launcher_settings', 'mac_launch', 'mac_game_install', 'mac_game_drop_view', 'mac_launcher_window']:
    obj = OUT / 'obj' / f'{name}.o'
    r = subprocess.run([CC, '-O2', '-fobjc-arc', '-std=gnu11', *COMMON, '-I', str(ROOT / 'macos'),
                        '-c', str(ROOT / 'macos' / f'{name}.m'), '-o', str(obj)],
                       capture_output=True, text=True)
    if r.returncode:
        print(f'FAIL {name}.m', r.stderr[-1500:]); sys.exit(1)
    launcher_objs.append(obj)

exe = OUT / 'burnout-mac'
(OUT / 'link.rsp').write_text('\n'.join(str(o) for o in objs + [host_obj, camera_obj, window_obj, tunnel_obj, gamepad_obj, game_mode_obj, recomplauncher_obj, *launcher_objs]))
# -oso_prefix: the debug map names object files relative to the tree, not by
# this machine's absolute path.
r = subprocess.run([CXX, '-o', str(exe), f'-Wl,-oso_prefix,{ROOT}', f'@{OUT / "link.rsp"}', str(args.jit_lib.resolve()), *EXTRA_LIBS,
                    '-framework', 'Cocoa', '-framework', 'Metal', '-framework', 'QuartzCore',
                    '-framework', 'CoreAudio', '-framework', 'AudioToolbox',
                    '-framework', 'AVFoundation', '-framework', 'CoreMedia', '-framework', 'CoreVideo',
                    '-framework', 'Network', '-framework', 'Security', '-framework', 'GameController',
                    # weak, optional: the packed dynamic-code table (AOT builds only)
                    '-Wl,-U,_port_dyn_table', '-Wl,-U,_port_dyn_count',
                    '-lm', '-lpthread'], capture_output=True, text=True)
if r.returncode:
    print('LINK_FAILED', r.stderr[-4000:]); sys.exit(1)
print(f'LINKED {exe} in {time.time() - t:.0f}s', flush=True)

dxvk = ROOT / 'third_party' / 'dxvk-macos' / 'lib' / 'libdxvk_d3d9.dylib'
if dxvk.exists():
    import shutil
    # Replace, never overwrite in place: macOS kills processes that load a
    # signed library whose file was rewritten under the same inode.
    (OUT / dxvk.name).unlink(missing_ok=True)
    shutil.copy2(dxvk, OUT / dxvk.name)
    print(f'COPIED {dxvk.name} next to the executable', flush=True)
else:
    print(f'NOTE no {dxvk}: build DXVK (macos/dxvk-native-macos.txt) or set PORT_DXVK_D3D9', flush=True)
