#!/bin/sh
# The notices of what is built into the engine besides its own two licences: licenses.sh SOURCE
# The texts are those of the source; json.hpp, zip and miniz come without theirs, so it is here.
set -eu
T=$1/thirdparty
part() { printf '\n\n======== %s\n\n' "$1"; }
mit() {
    cat <<'END'

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
END
}
echo "The picture engine is stable-diffusion.cpp (LICENSE) with ggml (LICENSE.ggml).
These are built into it too. The GCC runtime libraries inside are under the GPL 3
with the GCC Runtime Library Exception."
part "darts-clone"; cat "$T/LICENSE.darts_clone.txt"
part "Oniguruma"; cat "$T/oniguruma/COPYING"
part "utf8proc"; cat "$T/utf8proc/LICENSE.md"
part "stb_image, stb_image_resize, stb_image_write"; sed -n '/^ALTERNATIVE A - MIT/,/^SOFTWARE\.$/p' "$T/stb_image.h"
part "JSON for Modern C++"
echo "MIT License

Copyright (c) 2013-2022 Niels Lohmann
Copyright (c) 2008-2009 Björn Hoehrmann
Copyright (c) 2009 Florian Loitsch"; mit
part "zip"
echo "zip, by kuba-- (https://github.com/kuba--/zip). All Rights Reserved."; mit
part "miniz"
echo "Copyright 2013-2014 RAD Game Tools and Valve Software
Copyright 2010-2014 Rich Geldreich and Tenacious Software LLC"; mit
part "llamafile's matrix code, in ggml"; sed -n '1,/^$/p' "$1/ggml/src/ggml-cpu/llamafile/sgemm.cpp" | sed 's|^// \{0,1\}||'
part "YaRN, in ggml"
echo "Copyright (c) 2023 Jeffrey Quesnelle and Bowen Peng"; mit
