ARG NODE=24
FROM node:24-alpine3.23@sha256:5628fc5dfc8988bba1d56977ef27a39c4d42e3f33f6cf59c207e19e1379c8b35 AS node24
FROM node:26-alpine3.23@sha256:b8c56f4bf34a261b6f580d6b0bc56cee3bd0271208a8457935d47d5778b411cc AS node26
FROM node${NODE} AS engine
FROM rust:1.93.1-alpine@sha256:4fec02de605563c297c78a31064c8335bc004fa2b0bf406b1b99441da64e2d2d
RUN apk add --no-cache git openssh-client g++ libc-dev
COPY --from=engine /usr/local/bin/node /usr/local/bin/node
COPY --from=engine /usr/local/lib/node_modules/npm /usr/local/lib/node_modules/npm
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm && \
    ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx
ENV RUSTFLAGS="-C target-feature=-crt-static" CARGO_TARGET_DIR=/work/target/musl
WORKDIR /work
RUN node --version && npm --version && git --version && rustc --version
