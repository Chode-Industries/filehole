# From the top of the repo: docker build -f relay/Dockerfile .
FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY core core
COPY wagon wagon
COPY relay relay
COPY window window
COPY phone phone
RUN cargo build --release --locked -p hole-relay

FROM scratch
COPY --from=build /src/target/release/hole-relay /hole-relay
USER 65534:65534
ENTRYPOINT ["/hole-relay"]
