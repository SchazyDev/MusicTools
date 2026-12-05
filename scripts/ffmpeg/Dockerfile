# Минимальный ffmpeg для Music Tools: аудио-кодеки и контейнеры, без
# видео-библиотек (x264/x265/av1/vpx) и без лишних фильтров.
#
# Сборка (из корня репозитория):
#   docker build --output type=local,dest=build/ffmpeg scripts/ffmpeg
# Результат: build/ffmpeg/ffmpeg.exe

FROM debian:bookworm AS build

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get -o Acquire::Retries=8 update \
    && apt-get -o Acquire::Retries=8 install -y --no-install-recommends \
        make pkg-config nasm curl xz-utils ca-certificates \
        gcc libc6-dev \
        gcc-mingw-w64-x86-64-posix binutils-mingw-w64-x86-64 \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY build.sh /src/build.sh
RUN chmod +x /src/build.sh && /src/build.sh

FROM scratch
COPY --from=build /out/ /out/
