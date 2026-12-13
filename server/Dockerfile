# paradise-server, the online server of the port. Deployment: docs/ONLINE-SERVER.md.
#   docker build -t paradise-server server/
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --release --locked --bin paradise-server

FROM debian:bookworm-slim
# A fixed, unprivileged user: the certificate hook hands it the key files.
RUN useradd --system --uid 10001 --user-group --home-dir /data --shell /usr/sbin/nologin paradise
COPY --from=build /src/target/release/paradise-server /usr/local/bin/paradise-server
USER paradise
WORKDIR /data
VOLUME /data
# TLS tunnel (redirector, lobby, QoS HTTP); website (HTTPS, and HTTP for the
# redirect and ACME challenges); QoS probes; firewall test; relay.
EXPOSE 21841/tcp 443/tcp 80/tcp 17553/udp 17554/udp 17555/udp 17560/udp
ENTRYPOINT ["paradise-server"]
