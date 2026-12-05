#!/bin/sh
# Сборка минимального Windows-ffmpeg под Music Tools.
#
# Нужны только кодеки, которые реально вызывает приложение:
#   декодирование: все нативные (mp3, aac, flac, vorbis, opus, pcm, видео для -vn)
#   кодирование:   libmp3lame, libvorbis, flac, pcm_*, aac
#   контейнеры:    mp4/mov, mkv/webm, avi, flv, wmv/asf, mp3, wav, flac, ogg, aac
#   слияние:       mp4/mkv через -c copy (yt-dlp)
#
# Внешние библиотеки — только LAME и libvorbis. Видео-энкодеры не нужны:
# приложение всегда передаёт -vn или копирует поток.
set -eu

PREFIX=/opt
JOBS=$(nproc)
export PKG_CONFIG_PATH="$PREFIX/lib/pkgconfig"
export PKG_CONFIG_LIBDIR="$PREFIX/lib/pkgconfig"
export CFLAGS="-O2"
export CXXFLAGS="-O2"

fetch() {
    curl -fsSL --retry 3 -o "$2" "$1"
}

cd /src

# --- LAME: единственный MP3-энкодер, который использует приложение ---
fetch "https://downloads.sourceforge.net/project/lame/lame/3.100/lame-3.100.tar.gz" lame.tar.gz
tar xf lame.tar.gz
cd lame-3.100
./configure --host=x86_64-w64-mingw32 --prefix="$PREFIX" \
    --disable-shared --enable-static --disable-frontend --disable-gtktest
make -j"$JOBS"
make install
cd /src

# --- libogg + libvorbis: OGG-энкодер ---
fetch "https://downloads.xiph.org/releases/ogg/libogg-1.3.5.tar.gz" ogg.tar.gz
tar xf ogg.tar.gz
cd libogg-1.3.5
./configure --host=x86_64-w64-mingw32 --prefix="$PREFIX" \
    --disable-shared --enable-static
make -j"$JOBS"
make install
cd /src

fetch "https://downloads.xiph.org/releases/vorbis/libvorbis-1.3.7.tar.gz" vorbis.tar.gz
tar xf vorbis.tar.gz
cd libvorbis-1.3.7
./configure --host=x86_64-w64-mingw32 --prefix="$PREFIX" \
    --with-ogg="$PREFIX" --disable-shared --enable-static --disable-examples
make -j"$JOBS"
make install
cd /src

# --- ffmpeg 7.1.1: только нативные кодеки и контейнеры ---
fetch "https://ffmpeg.org/releases/ffmpeg-7.1.1.tar.xz" ffmpeg.tar.xz
tar xf ffmpeg.tar.xz
cd ffmpeg-7.1.1

./configure \
    --prefix="$PREFIX/ffmpeg" \
    --arch=x86_64 --target-os=mingw32 \
    --cross-prefix=x86_64-w64-mingw32- --enable-cross-compile \
    --pkg-config=pkg-config \
    --enable-static --disable-shared \
    --pkg-config-flags=--static \
    --extra-cflags="-I$PREFIX/include" \
    --extra-ldflags="-L$PREFIX/lib -static -static-libgcc" \
    --disable-autodetect \
    --disable-doc --disable-debug \
    --disable-ffplay --disable-ffprobe \
    --disable-avdevice --disable-postproc \
    --disable-iconv \
    --enable-libmp3lame --enable-libvorbis \
    --enable-schannel --enable-w32threads

make -j"$JOBS"
make install

mkdir -p /out
cp "$PREFIX/ffmpeg/bin/ffmpeg.exe" /out/ffmpeg.exe
x86_64-w64-mingw32-strip /out/ffmpeg.exe
ls -lh /out/ffmpeg.exe
