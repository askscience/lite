#!/bin/sh
# Builds the C and C++ engines lite-voice links statically, once, on Alpine
# (musl): Vosk (vosk-api + Kaldi + OpenFst + OpenBLAS + CLAPACK) and
# eSpeak NG, with eSpeak NG's data for Lite's languages.
#
#   build.sh WORK OUT
#
# WORK holds the downloads and the build trees (about 4 GB); OUT receives
#   lib/liblitevoice.a     every engine object, one archive
#   lib/libstdc++.a, lib/libgcc.a   the C++ runtime they need (from Alpine's GCC)
#   include/               vosk_api.h, speak_lib.h, espeak_ng.h
#   share/espeak-ng-data/  phonemes, voices and the dictionaries of LANGS
#   VERSION                the pins below
# and next to OUT the archive lite-voice-native-<NATIVE_VERSION>-<arch>-musl.tar.zst
# with its .sha256.
#
# Runs in any Alpine with build-base, cmake, autoconf, automake, libtool,
# linux-headers, bash, perl, python3, curl, zstd: an `alpine` container in CI
# (the voice-native job of .github/workflows/publish.yml) or an unshared chroot on a laptop
# (voice/README.md). Every source is pinned by URL and SHA-256.
#
# The objects are compiled for -march=bonnell (the Atom N2600: SSSE3, no
# SSE4.1): the baseline every Lite binary targets. OpenBLAS picks its kernels
# at run time (DYNAMIC_ARCH), so an AVX2 or AVX-512 CPU still gets its own.

set -eu

NATIVE_VERSION=1
WORK=$(mkdir -p "$1" && cd "$1" && pwd)
OUT=$(mkdir -p "$2" && cd "$2" && pwd)
JOBS=${JOBS:-$(nproc)}
ARCH=$(uname -m)
CFLAGS_BASE="-O3 -march=bonnell -mtune=generic -fno-plt -ffunction-sections -fdata-sections"

# Lite's 26 interface languages: their eSpeak NG dictionaries are kept.
LANGS="bg cs da de el en es et fi fr ga hr hu it lt lv mt nl pl pt ro ru sk sl sv uk"

DL=$WORK/dl
SRC=$WORK/src
mkdir -p "$DL" "$SRC"

fetch() { # fetch <name> <sha256> <url>
    f=$DL/$1
    if [ ! -f "$f" ] || ! echo "$2  $f" | sha256sum -c - >/dev/null 2>&1; then
        curl -fsSL --retry 3 -o "$f.part" "$3"
        mv "$f.part" "$f"
    fi
    echo "$2  $f" | sha256sum -c - >/dev/null || { echo "checksum mismatch: $1" >&2; exit 1; }
}

unpack() { # unpack <name> <dir>: the archive's single top folder becomes <dir>
    rm -rf "$SRC/$2" "$SRC/.x"
    mkdir -p "$SRC/.x"
    tar xzf "$DL/$1" -C "$SRC/.x"
    mv "$SRC/.x"/* "$SRC/$2"
    rmdir "$SRC/.x"
}

VOSK_REV=a7bf6a51e299152a8fb496b928a21eb79a1d7bea      # v0.3.50
KALDI_REV=bc5baf14231660bd50b7d05788865b4ac6c34481     # alphacep/kaldi, branch vosk
OPENFST_REV=18e94e63870ebcf79ebb42b7035cd3cb626ec090   # alphacep/openfst, master
CLAPACK_REV=f4e1647de96343fb20eea08a9d4f0e0d04c31c51   # alphacep/clapack, branch v3.2.1
OPENBLAS_VER=0.3.30
ESPEAK_VER=1.52.0

fetch vosk-api.tar.gz 3b75f89eebd1e28635a338d54f21fb853ef561c3a1f37a05c672a29f022eede6 \
    "https://github.com/alphacep/vosk-api/archive/$VOSK_REV.tar.gz"
fetch kaldi.tar.gz be5ee5e9bd2902f43beef8ab1a117525e0813010d660dfe4d22eb7ddee14aede \
    "https://github.com/alphacep/kaldi/archive/$KALDI_REV.tar.gz"
fetch openfst.tar.gz 6cd619276b8064f1d27e0f58433e7611d62739c1d65f2ef91a2a9e93e30ce312 \
    "https://github.com/alphacep/openfst/archive/$OPENFST_REV.tar.gz"
fetch clapack.tar.gz 45a337a2df781b11c4605e92e91915ea065d6c88ab239196d03dc1ed91b5a169 \
    "https://github.com/alphacep/clapack/archive/$CLAPACK_REV.tar.gz"
fetch openblas.tar.gz 27342cff518646afb4c2b976d809102e368957974c250a25ccc965e53063c95d \
    "https://github.com/OpenMathLib/OpenBLAS/releases/download/v$OPENBLAS_VER/OpenBLAS-$OPENBLAS_VER.tar.gz"
fetch espeak-ng.tar.gz bb4338102ff3b49a81423da8a1a158b420124b055b60fa76cfb4b18677130a23 \
    "https://github.com/espeak-ng/espeak-ng/archive/refs/tags/$ESPEAK_VER.tar.gz"

stamp() { [ -f "$WORK/.done-$1" ]; }
done_() { touch "$WORK/.done-$1"; }

KALDI=$SRC/kaldi
BLAS=$KALDI/tools/OpenBLAS/install
FST=$KALDI/tools/openfst

if ! stamp kaldi-src; then
    unpack kaldi.tar.gz kaldi
    done_ kaldi-src
fi

# OpenBLAS: BLAS only (LAPACK comes from CLAPACK, in C), one thread (Lite
# runs one recognizer at a time; threads would fight the desktop on two
# cores), kernels chosen at run time among the listed CPUs.
if ! stamp openblas; then
    unpack openblas.tar.gz openblas
    make -C "$SRC/openblas" -j "$JOBS" -s \
        TARGET=PRESCOTT DYNAMIC_ARCH=1 \
        DYNAMIC_LIST="CORE2 ATOM NEHALEM SANDYBRIDGE HASWELL ZEN SKYLAKEX COOPERLAKE" \
        USE_THREAD=0 USE_LOCKING=1 NO_LAPACK=1 NOFORTRAN=1 NO_SHARED=1 NO_CBLAS=0 \
        COMMON_OPT="-O2 -ffunction-sections -fdata-sections" libs
    make -C "$SRC/openblas" -s PREFIX="$BLAS" NO_SHARED=1 NO_LAPACK=1 NOFORTRAN=1 install
    # Kaldi's configure looks for the shared library before using the static one.
    : > "$BLAS/lib/libopenblas.so"
    # Kaldi includes lapacke.h for LAPACK's declarations (CLAPACK provides the code).
    cp "$SRC/openblas/lapack-netlib/LAPACKE/include/"*.h "$BLAS/include/"
    # CLAPACK's functions (f2c) take no hidden string lengths.
    sed -i 's/^#define LAPACK_FORTRAN_STRLEN_END$//' "$BLAS/include/lapack.h"
    done_ openblas
fi

# CLAPACK (LAPACK translated to C, 32-bit integers like OpenBLAS). Its own
# reference BLAS is not used: LAPACK calls OpenBLAS.
if ! stamp clapack; then
    unpack clapack.tar.gz clapack
    mkdir -p "$SRC/clapack/BUILD"
    (cd "$SRC/clapack/BUILD" && cmake .. -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_C_FLAGS="$CFLAGS_BASE -std=gnu99 -w" -DCMAKE_POLICY_VERSION_MINIMUM=3.5 >/dev/null &&
        make -j "$JOBS" -s f2c lapack)
    cp "$SRC/clapack/BUILD/F2CLIBS/libf2c/libf2c.a" "$SRC/clapack/BUILD/SRC/liblapack.a" "$BLAS/lib/"
    # Kaldi's configure names libblas.a; an empty archive keeps OpenBLAS the only BLAS.
    ar rc "$BLAS/lib/libblas.a"
    done_ clapack
fi

if ! stamp openfst; then
    rm -rf "$FST"
    unpack openfst.tar.gz openfst-src
    (cd "$SRC/openfst-src" && autoreconf -i >/dev/null 2>&1 &&
        CFLAGS="$CFLAGS_BASE" CXXFLAGS="$CFLAGS_BASE" ./configure --prefix="$FST" \
            --enable-static --disable-shared --enable-far --enable-ngram-fsts \
            --enable-lookahead-fsts --disable-bin >/dev/null &&
        make -j "$JOBS" -s >/dev/null && make -s install >/dev/null)
    # Kaldi's configure reads the version from the source Makefile.
    cp "$SRC/openfst-src/Makefile" "$FST/Makefile"
    done_ openfst
fi

if ! stamp kaldi; then
    cd "$KALDI/src"
    # OpenBLAS and OpenFst sit where Kaldi looks by default (tools/).
    ./configure --mathlib=OPENBLAS_CLAPACK --static --use-cuda=no >/dev/null
    # musl has no execinfo.h (backtraces); -O3 and the Atom baseline.
    sed -i -e 's: -DHAVE_EXECINFO_H=1::' -e 's: -O1 : -O3 :' kaldi.mk
    {
        echo 'CXXFLAGS := $(filter-out -g,$(CXXFLAGS)) -march=bonnell -mtune=generic -ffunction-sections -fdata-sections'
    } >> kaldi.mk
    make -j "$JOBS" -s online2 rnnlm >/dev/null
    cd "$WORK"
    done_ kaldi
fi

if ! stamp vosk; then
    unpack vosk-api.tar.gz vosk
    cd "$SRC/vosk/src"
    for f in recognizer language_model model spk_model vosk_api postprocessor; do
        g++ $CFLAGS_BASE -std=c++17 -Wno-deprecated-declarations -DFST_NO_DYNAMIC_LINKING \
            -I. -I"$KALDI/src" -I"$FST/include" -I"$BLAS/include" -c -o "$f.o" "$f.cc" &
    done
    wait
    rm -f libvosk.a
    ar rcs libvosk.a recognizer.o language_model.o model.o spk_model.o vosk_api.o postprocessor.o
    cd "$WORK"
    done_ vosk
fi

if ! stamp espeak; then
    unpack espeak-ng.tar.gz espeak-ng
    mkdir -p "$SRC/espeak-ng/build"
    (cd "$SRC/espeak-ng/build" && cmake .. -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_C_FLAGS="$CFLAGS_BASE" -DCMAKE_CXX_FLAGS="$CFLAGS_BASE" \
        -DBUILD_SHARED_LIBS=OFF -DUSE_ASYNC=OFF -DUSE_MBROLA=OFF -DUSE_LIBSONIC=OFF \
        -DUSE_LIBPCAUDIO=OFF -DUSE_SPEECHPLAYER=OFF -DUSE_KLATT=ON \
        -DESPEAK_BUILD_MANPAGES=OFF >/dev/null &&
        make -j "$JOBS" -s >/dev/null 2>&1)
    done_ espeak
fi

# One archive with every object, then the C++ runtime beside it.
rm -rf "$OUT/lib" "$OUT/include" "$OUT/share"
mkdir -p "$OUT/lib" "$OUT/include" "$OUT/share"
{
    echo "CREATE $OUT/lib/liblitevoice.a"
    echo "ADDLIB $SRC/vosk/src/libvosk.a"
    for l in online2 decoder ivector gmm tree feat lat lm rnnlm hmm nnet3 transform cudamatrix matrix fstext util base; do
        echo "ADDLIB $KALDI/src/$l/kaldi-$l.a"
    done
    echo "ADDLIB $FST/lib/libfst.a"
    echo "ADDLIB $FST/lib/libfstngram.a"
    echo "ADDLIB $BLAS/lib/libopenblas.a"
    echo "ADDLIB $BLAS/lib/liblapack.a"
    echo "ADDLIB $BLAS/lib/libf2c.a"
    find "$SRC/espeak-ng/build" -name '*.a' | sort | sed 's/^/ADDLIB /'
    echo "SAVE"
    echo "END"
} | ar -M
ranlib "$OUT/lib/liblitevoice.a"
cp /usr/lib/libstdc++.a "$OUT/lib/"
cp "$(gcc -print-libgcc-file-name)" "$OUT/lib/libgcc.a"
cp "$SRC/vosk/src/vosk_api.h" "$OUT/include/"
cp "$SRC/espeak-ng/src/include/espeak-ng/speak_lib.h" "$SRC/espeak-ng/src/include/espeak-ng/espeak_ng.h" "$OUT/include/"

# eSpeak NG's data: phonemes, intonations, language and voice definitions,
# and the dictionaries of Lite's languages only.
D=$SRC/espeak-ng/build/espeak-ng-data
E=$OUT/share/espeak-ng-data
mkdir -p "$E"
cp -r "$D/lang" "$D/voices" "$E/"
cp "$D/phondata" "$D/phonindex" "$D/phontab" "$D/intonations" "$E/"
for l in $LANGS; do
    cp "$D/${l}_dict" "$E/"
done

cat > "$OUT/VERSION" <<EOF
native $NATIVE_VERSION ($ARCH, musl, -march=bonnell)
vosk-api $VOSK_REV (v0.3.50)
kaldi $KALDI_REV
openfst $OPENFST_REV
clapack $CLAPACK_REV
openblas $OPENBLAS_VER
espeak-ng $ESPEAK_VER
EOF

NAME=lite-voice-native-$NATIVE_VERSION-$ARCH-musl.tar.zst
(cd "$OUT" && tar cf - VERSION lib include share | zstd -q -19 -T0 -f -o "../$NAME")
(cd "$OUT/.." && sha256sum "$NAME" > "$NAME.sha256" && cat "$NAME.sha256")
