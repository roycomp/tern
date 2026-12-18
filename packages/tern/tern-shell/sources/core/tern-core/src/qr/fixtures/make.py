# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
#
# Makes the QR encoder's reference fixtures (../tests.rs) with segno 1.6.6, once; the tests
# only read the files. segno's pure-Python wheel unpacked anywhere, then:
#
#   python3 -I make.py <the folder holding segno/> <this folder>
#
# Each fixture: "; data <hex>", "; version <v> mask <m>", then the symbol's rows ('#' dark,
# '.' light), no quiet zone. Byte mode, level M, never Micro QR; the mask is segno's own
# choice unless the name says it was forced.
#
# One fix to segno first: its write_padding_bits (encoder.py) adds 8 zero bits when the
# stream already ends on a byte boundary, which byte mode's 4 + 8 bit header and full
# terminator always do below version 10, so its symbols carry a 0x00 codeword before the pad
# codewords. ISO/IEC 18004:2015, 7.4.10, adds zeros only up to the boundary; the fixtures
# follow the standard (everything else, error correction, placement, masks, format and
# version information, is segno's own).
import sys

sys.path.insert(0, sys.argv[1])
import segno  # noqa: E402
from segno import consts, encoder  # noqa: E402


def write_padding_bits(buff, version, length):
    if version not in (consts.VERSION_M1, consts.VERSION_M3):
        buff.extend([0] * ((8 - (length % 8)) % 8))


encoder.write_padding_bits = write_padding_bits

OUT = sys.argv[2]

CASES = [
    ("hello", b"HELLO", None),
    ("example", b"https://example.test/", None),
    # a setup URL as the box shows it, an invented private address
    ("setup-v4", b"http://192.168.77.23:8377/setup?code=482916", None),
    ("setup-v6", b"http://[fd12:3456:789a::23]:8377/setup?code=000123", None),
    ("utf8", "Tern \u2013 setup \u2713 caf\u00e9".encode(), None),
    ("v7", bytes(range(32, 127)) + b"0123456789abcdefghijklm", None),
    ("v8", bytes(range(32, 127)) + b"0123456789abcdefghijklmnopqrstuvwxyz", None),
    ("v9", bytes((i * 37 + 11) % 256 for i in range(175)), None),
    ("v10", bytes((i * 101 + 7) % 256 for i in range(213)), None),
] + [("hello-mask%d" % m, b"HELLO", m) for m in range(8)]

for name, data, mask in CASES:
    qr = segno.make_qr(data, error="m", mode="byte", boost_error=False, mask=mask)
    rows = ["".join("#" if b else "." for b in row) for row in qr.matrix]
    with open("%s/%s.txt" % (OUT, name), "w") as f:
        f.write("; data %s\n" % data.hex())
        f.write("; version %d mask %d\n" % (qr.version, qr.mask))
        f.write("\n".join(rows) + "\n")
    print(name, qr.version, qr.mask, qr.designator)
