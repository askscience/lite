#!/usr/bin/env python3
"""Fetches what the Oorbit package needs of Godot, checked by SHA-256.

    packaging/games/fetch-godot.py editor FILE      the editor, which packs the game's data
    packaging/games/fetch-godot.py template FILE    the Linux release template (GNU C library)

The export templates are one 1.2 GB archive with every platform in it: only
the 27 MB of the Linux one are downloaded, with ranged requests. The sums are of
the unpacked programs. To raise the version: new VERSION, run it, and put the
sums it prints here after checking them against an official download.
"""

import hashlib
import io
import os
import sys
import urllib.request
import zipfile

VERSION = "4.7.2-stable"
BASE = f"https://github.com/godotengine/godot/releases/download/{VERSION}"
FILES = {
    "editor": (f"{BASE}/Godot_v{VERSION}_linux.x86_64.zip", f"Godot_v{VERSION}_linux.x86_64",
               "8d106cbe6144c2dc7e881d61d2429c1a8a76e6b22ef48bd5e48dcf934953f71e"),
    "template": (f"{BASE}/Godot_v{VERSION}_export_templates.tpz", "templates/linux_release.x86_64",
                 "d9f79ab89b5ae369aeed11c6052d402e8218cd503bf85b4a235f9c30c46a7c63"),
}


class Remote(io.RawIOBase):
    """A file on a web server that answers ranged requests."""

    def __init__(self, url):
        with urllib.request.urlopen(urllib.request.Request(url, method="HEAD")) as r:
            # The address the release redirects to, valid for some minutes.
            self.url, self.size = r.url, int(r.headers["Content-Length"])
        self.at = 0

    def readable(self):
        return True

    def seekable(self):
        return True

    def tell(self):
        return self.at

    def seek(self, offset, whence=0):
        self.at = offset + (0, self.at, self.size)[whence]
        return self.at

    def readinto(self, buf):
        end = min(self.at + len(buf), self.size)
        if end <= self.at:
            return 0
        req = urllib.request.Request(self.url, headers={"Range": f"bytes={self.at}-{end - 1}"})
        with urllib.request.urlopen(req) as r:
            if r.status != 206:
                raise OSError("the server does not answer ranged requests")
            data = r.read()
        buf[:len(data)] = data
        self.at += len(data)
        return len(data)


def main():
    if len(sys.argv) != 3 or sys.argv[1] not in FILES:
        sys.exit(__doc__)
    url, member, want = FILES[sys.argv[1]]
    with zipfile.ZipFile(io.BufferedReader(Remote(url), 4 << 20)) as z:
        data = z.read(member)
    got = hashlib.sha256(data).hexdigest()
    if got != want:
        sys.exit(f"{member}: SHA-256 {got}, want {want}")
    with open(sys.argv[2], "wb") as f:
        f.write(data)
    os.chmod(sys.argv[2], 0o755)
    print(f"{sys.argv[2]}: {len(data)} bytes, SHA-256 checked")


if __name__ == "__main__":
    main()
