FROM rust:1-slim-bookworm AS build
WORKDIR /app

# Build dependencies on their own layer so code changes don't refetch them.
COPY Cargo.toml Cargo.lock* ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release && rm -rf src

COPY src ./src
RUN touch src/main.rs && cargo test --release && cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /app/target/release/job-search /usr/local/bin/job-search
USER nobody
CMD ["job-search"]
