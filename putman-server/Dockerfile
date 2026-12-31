ARG RUNTIME=debian:bookworm-slim

FROM rust:1.95-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM ${RUNTIME}
RUN apt-get update && apt-get install -y --no-install-recommends git && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /data putman \
    && mkdir /data && chown putman /data
COPY --from=build /src/target/release/putman-server /usr/local/bin/
USER putman
ENV PUTMAN_LISTEN=0.0.0.0:8787 PUTMAN_DATA_DIR=/data
VOLUME /data
EXPOSE 8787
HEALTHCHECK --interval=30s --timeout=5s CMD ["putman-server", "healthcheck"]
ENTRYPOINT ["putman-server"]
