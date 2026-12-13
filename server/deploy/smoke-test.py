#!/usr/bin/env python3
"""Checks a deployed paradise-server from outside, the way the game reaches it.

    python3 server/deploy/smoke-test.py burnout.example.com [--port 21841] [--ca test-ca.pem]

1. TLS 1.3 to the tunnel port, certificate checked against the system's roots
   (or --ca) for the host name, as the port's TLS proxy checks it.
2. Redirector through the tunnel: `@tic` + `@dir`, prints where the lobby is.
3. QoS HTTP through the tunnel: `/qos/qos` hands out a probe ticket.
4. One UDP latency probe to the QoS port: proves UDP reaches the server and
   comes back (the relay, UDP 17560, needs the same firewall opening).
5. The website: HTTPS on --web-port (443) with the security headers, the
   service worker, and plain HTTP on --http-port (80) redirecting to HTTPS.
   --no-web skips it.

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
    parser.add_argument("--web-port", type=int, default=443, help="website HTTPS port (default 443)")
    parser.add_argument("--http-port", type=int, default=80, help="website HTTP port, 0 to skip (default 80)")
    parser.add_argument("--no-web", action="store_true", help="skip the website checks")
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
    if not args.no_web:
        check_website(args, context)
    print("all checks passed")


def http_get(stream, host, path):
    stream.sendall(f"GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n".encode())
    stream.settimeout(10)
    head, _, body = read_until_closed(stream, 262144).partition(b"\r\n\r\n")
    lines = head.decode(errors="replace").split("\r\n")
    headers = {}
    for line in lines[1:]:
        name, _, value = line.partition(":")
        headers.setdefault(name.strip().lower(), value.strip())
    return lines[0], headers, body


def check_website(args, context):
    authority = args.host if args.web_port == 443 else f"{args.host}:{args.web_port}"
    origin = f"https://{authority}"
    raw = socket.create_connection((args.host, args.web_port), timeout=10)
    with context.wrap_socket(raw, server_hostname=args.host) as stream:
        status, headers, body = http_get(stream, authority, "/")
    if " 200 " not in status + " " or b"Burnout Paradise" not in body:
        sys.exit(f"FAIL website: {origin}/ answered {status!r}")
    wanted = {
        "strict-transport-security": "max-age=",
        "content-security-policy": "default-src 'none'",
        "x-frame-options": "DENY",
        "x-content-type-options": "nosniff",
    }
    for name, part in wanted.items():
        if part not in headers.get(name, ""):
            sys.exit(f"FAIL website: header {name} missing or wrong: {headers.get(name)!r}")
    cookie = headers.get("set-cookie", "")
    if cookie and not all(flag in cookie for flag in ("Secure", "HttpOnly", "SameSite")):
        sys.exit(f"FAIL website: cookie without Secure/HttpOnly/SameSite: {cookie!r}")
    print(f"ok   website: {origin}/ with HSTS, CSP and frame protection")
    raw = socket.create_connection((args.host, args.web_port), timeout=10)
    with context.wrap_socket(raw, server_hostname=args.host) as stream:
        status, headers, _ = http_get(stream, authority, "/sw.js")
    if " 200 " not in status + " " or "javascript" not in headers.get("content-type", ""):
        sys.exit(f"FAIL website: /sw.js answered {status!r}")
    print("ok   website: service worker served")
    if args.http_port:
        try:
            with socket.create_connection((args.host, args.http_port), timeout=10) as plain:
                status, headers, _ = http_get(plain, args.host, "/friends")
        except OSError as error:
            sys.exit(f"FAIL http: port {args.http_port}: {error} (TCP 80 forwarded? --http-port 0 skips this)")
        if " 301 " not in status + " " or headers.get("location") != f"{origin}/friends":
            sys.exit(f"FAIL http: expected a redirect to {origin}/friends, got {status!r} {headers.get('location')!r}")
        print(f"ok   http: port {args.http_port} redirects to {origin}")


if __name__ == "__main__":
    main()
