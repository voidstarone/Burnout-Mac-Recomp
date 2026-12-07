#!/usr/bin/env python3
"""Checks a deployed paradise-server from outside, the way the game reaches it.

    python3 server/deploy/smoke-test.py burnout.example.com [--port 21841] [--ca test-ca.pem]

1. TLS 1.3 to the tunnel port, certificate checked against the system's roots
   (or --ca) for the host name, as the port's TLS proxy checks it.
2. Redirector through the tunnel: `@tic` + `@dir`, prints where the lobby is.
3. QoS HTTP through the tunnel: `/qos/qos` hands out a probe ticket.
4. One UDP latency probe to the QoS port: proves UDP reaches the server and
   comes back (the relay, UDP 17560, needs the same firewall opening).

Uses only the Python standard library. Exits non-zero on the first failure.
"""
import argparse
import re
import socket
import ssl
import struct
import sys

TUNNEL_MAGIC = b"PTN1"
REDIRECTOR_PORT = 21841
QOS_HTTP_PORT = 17552


def packet(command, body):
    data = body.encode() + b"\0"
    return command.encode() + b"\0\0\0\0" + struct.pack(">I", 12 + len(data)) + data


def tunnel(args, context, service_port):
    raw = socket.create_connection((args.host, args.port), timeout=10)
    stream = context.wrap_socket(raw, server_hostname=args.host)
    stream.sendall(TUNNEL_MAGIC + struct.pack(">H", service_port))
    return stream


def read_until_closed(stream, limit=65536):
    data = b""
    while len(data) < limit:
        try:
            chunk = stream.recv(4096)
        except (ssl.SSLEOFError, ConnectionResetError):
            break
        if not chunk:
            break
        data += chunk
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("host")
    parser.add_argument("--port", type=int, default=21841, help="TLS tunnel port (default 21841)")
    parser.add_argument("--ca", help="PEM file to trust instead of the system roots (test servers)")
    args = parser.parse_args()

    context = ssl.create_default_context(cafile=args.ca)
    context.minimum_version = ssl.TLSVersion.TLSv1_3

    with tunnel(args, context, REDIRECTOR_PORT) as stream:
        print(f"ok   TLS: {stream.version()}, certificate valid for {args.host}")
        stream.sendall(packet("@tic", "RC4+MD5-V2") +
                       packet("@dir", "VERS=smoke-test\nSKU=PC\nSLUS=smoke-test\nSDKVERS=6.4.0.0\nBUILDDATE=smoke-test\n"))
        stream.settimeout(10)
        reply = stream.recv(4096)
    if reply[:4] != b"@dir":
        sys.exit(f"FAIL redirector: unexpected reply {reply[:16]!r}")
    fields = dict(line.split("=", 1) for line in reply[12:].rstrip(b"\0").decode().splitlines() if "=" in line)
    public = fields.get("ADDR")
    print(f"ok   redirector: lobby at {public}:{fields.get('PORT')}")
    resolved = socket.gethostbyname(args.host)
    if public != resolved:
        print(f"WARN {args.host} resolves to {resolved} but the server hands out {public} (--public-address)")

    with tunnel(args, context, QOS_HTTP_PORT) as stream:
        stream.sendall(f"GET /qos/qos HTTP/1.1\r\nHost: {args.host}\r\n\r\n".encode())
        stream.settimeout(10)
        response = read_until_closed(stream).decode(errors="replace")
    found = {key: re.search(f"<{key}>(\\d+)</{key}>", response) for key in ("qosport", "requestid", "reqsecret")}
    if not all(found.values()):
        sys.exit(f"FAIL qos http: {response[:200]!r}")
    qos_port, request_id, secret = (int(found[key].group(1)) for key in ("qosport", "requestid", "reqsecret"))
    print(f"ok   qos http: probe ticket {request_id}")

    probe = struct.pack(">5I", 1, request_id, secret, 0, 0x5a5a5a5a)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.settimeout(5)
        for _ in range(3):
            udp.sendto(probe, (public, qos_port))
            try:
                answer, _ = udp.recvfrom(256)
                break
            except socket.timeout:
                continue
        else:
            sys.exit(f"FAIL udp: no answer from {public}:{qos_port} (firewall? UDP 17553-17555 and 17560 must be open)")
    seen = socket.inet_ntoa(answer[20:24])
    print(f"ok   udp: probe answered, the server sees this machine as {seen}:{struct.unpack('>H', answer[24:26])[0]}")
    print("all checks passed")


if __name__ == "__main__":
    main()
