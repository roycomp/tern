#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
# Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
"""Build time only (package.mk's post_install; not installed): the NT hash of the password
on standard input (one line), as smbpasswd writes it, for /usr/share/tern-ssh/default-nt-hash.
The NT hash is MD4 (RFC 1320) of the password in UTF-16LE; MD4 is written out here because
a build host's OpenSSL may not offer it.
"""
import struct
import sys


def md4(data):
    def left(x, n):
        x &= 0xFFFFFFFF
        return ((x << n) | (x >> (32 - n))) & 0xFFFFFFFF

    h = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476]
    pad = b"\x80" + b"\0" * ((55 - len(data)) % 64)
    data += pad + struct.pack("<Q", len(data) * 8)
    for block in range(0, len(data), 64):
        x = struct.unpack("<16I", data[block:block + 64])
        a, b, c, d = h
        for i in range(48):
            if i < 16:
                f, k, s, add = (b & c) | (~b & d), i, (3, 7, 11, 19)[i % 4], 0
            elif i < 32:
                f = (b & c) | (b & d) | (c & d)
                k, s, add = (i % 4) * 4 + (i - 16) // 4, (3, 5, 9, 13)[i % 4], 0x5A827999
            else:
                f = b ^ c ^ d
                k = (0, 8, 4, 12, 2, 10, 6, 14, 1, 9, 5, 13, 3, 11, 7, 15)[i - 32]
                s, add = (3, 9, 11, 15)[i % 4], 0x6ED9EBA1
            a, b, c, d = d, left(a + f + x[k] + add, s), b, c
        h = [(v + w) & 0xFFFFFFFF for v, w in zip(h, (a, b, c, d))]
    return struct.pack("<4I", *h)


def nt_hash(password):
    return md4(password.encode("utf-16-le")).hex().upper()


if __name__ == "__main__":
    line = sys.stdin.buffer.readline().rstrip(b"\n")
    print(nt_hash(line.decode("utf-8")))
