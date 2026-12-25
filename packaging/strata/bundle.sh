#!/bin/sh
# In a Debian 13 container with liteaura-strata-rdna1 installed: the engine, the ROCm
# libraries it was built against (gfx1010 only), its Python and the C library they all need,
# in one folder that runs on any distribution, musl ones too. Written to /out.
set -eu
FROM=/usr/lib/liteaura-strata
E=/tmp/engine
L=$E/lib
mkdir -p "$L" "$E/bin" "$E/python" "$E/.venv-tools/bin"
cp -aL "$FROM/terminal" "$FROM/engine" "$FROM/STRATA_COMMIT" "$E/"
cp "$FROM/bin/strata" "$E/bin/strata.bin"
# Linked with hipBLAS and never calls it: it would bring rocSOLVER along, 1.6 GB.
if nm -D --undefined-only "$E/bin/strata.bin" | grep -q ' hipblas'; then echo "strata calls hipBLAS now: keep it"; exit 1; fi
patchelf --remove-needed libhipblas.so.0 "$E/bin/strata.bin"

# Python: its standard library without what a server never opens, and the packages of the
# API server and of the conversion.
PY=$(python3 -c 'import sys; print("%d.%d" % sys.version_info[:2])')
cp "/usr/bin/python$PY" "$E/bin/python.bin"
mkdir -p "$E/python/lib"
cp -aL "/usr/lib/python$PY" "$E/python/lib/"
(cd "$E/python/lib/python$PY" && rm -rf test idlelib tkinter turtledemo ensurepip lib2to3 pydoc_data config-*)
mkdir -p "$E/python/lib/python3/dist-packages"
# Where the Python of Debian looks.
for m in numpy jinja2 markupsafe regex yaml tqdm requests urllib3 idna certifi chardet charset_normalizer PIL psutil zstandard; do
    for f in /usr/lib/python3/dist-packages/$m /usr/lib/python3/dist-packages/_$m /usr/lib/python3/dist-packages/$m.py; do
        [ ! -e "$f" ] || cp -aL "$f" "$E/python/lib/python3/dist-packages/"
    done
done
find "$E" -name __pycache__ -prune -exec rm -rf {} +
find "$E/python" -type d \( -name tests -o -name test \) -prune -exec rm -rf {} +
# Debian's certifi names a file of the system, which others keep elsewhere.
C=$E/python/lib/python3/dist-packages/certifi
cp /etc/ssl/certs/ca-certificates.crt "$C/cacert.pem"
sed -i "s|^DEBIAN_CA_CERTS_PATH = .*|DEBIAN_CA_CERTS_PATH = __file__.rsplit('/', 1)[0] + '/cacert.pem'|" "$C/core.py"
grep -q "cacert.pem'" "$C/core.py"

# Every library any of it loads, under the name it is asked by.
{ echo "$E/bin/strata.bin"; echo "$E/bin/python.bin"; find "$E/python" -name '*.so*' -type f; } | while read -r f; do ldd "$f" 2>/dev/null || true; done \
    | awk '$2 == "=>" && $3 ~ /^\// {print $3} $1 ~ /^\/.*ld-linux/ {print $1}' | sort -u | while read -r f; do cp -Lf "$f" "$L/$(basename "$f")"; done
# Opened by name while running: who the user is and where a host is.
for f in libnss_files.so.2 libnss_dns.so.2 libresolv.so.2 libgcc_s.so.1; do cp -Lf "/lib/x86_64-linux-gnu/$f" "$L/"; done
strip --strip-unneeded "$L"/*.so* "$E"/bin/*.bin 2>/dev/null || true

# rocBLAS' kernels: those of these cards alone.
K=$(find / -xdev -type d -path '*rocblas*' -name library | head -1)
[ -n "$K" ] || { echo "rocBLAS' kernels were not found"; exit 1; }
mkdir -p "$E/rocblas"
find "$K" -maxdepth 1 -type f \( -name '*gfx1010*' -o ! -name '*gfx*' \) -exec cp {} "$E/rocblas/" \;

# Started through their own loader, so the system's C library does not matter.
cat > "$E/bin/strata" <<'RUN'
#!/bin/sh
D=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
export ROCBLAS_TENSILE_LIBPATH="$D/rocblas"
exec "$D/lib/ld-linux-x86-64.so.2" --library-path "$D/lib" --argv0 "$0" "$D/bin/strata.bin" "$@"
RUN
cat > "$E/.venv-tools/bin/python" <<'RUN'
#!/bin/sh
D=$(cd "$(dirname "$(readlink -f "$0")")/../.." && pwd)
export PYTHONHOME="$D/python" PYTHONNOUSERSITE=1 PYTHONDONTWRITEBYTECODE=1
unset PYTHONPATH LD_LIBRARY_PATH LD_PRELOAD
exec "$D/lib/ld-linux-x86-64.so.2" --library-path "$D/lib" --argv0 "$D/.venv-tools/bin/python" "$D/bin/python.bin" "$@"
RUN
chmod 755 "$E/bin/strata" "$E/.venv-tools/bin/python"

# Licences: Debian's own record of each library.
mkdir -p "$E/licenses"
for f in "$L"/*; do
    p=$(dpkg -S "*/$(basename "$f")" 2>/dev/null | head -1 | cut -d: -f1)
    [ -z "$p" ] || [ ! -e "/usr/share/doc/$p/copyright" ] || cp -L "/usr/share/doc/$p/copyright" "$E/licenses/$p"
done
cp -L /usr/share/doc/liteaura-strata-rdna1/copyright "$E/licenses/strata"
du -sh "$E" "$L" "$E/python" "$E/rocblas" "$E/terminal"
tar -C /tmp --hard-dereference --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -cf - engine | pigz -9n > /out/strata-rdna1-x86_64.tar.gz
ls -l /out; sha256sum /out/strata-rdna1-x86_64.tar.gz
