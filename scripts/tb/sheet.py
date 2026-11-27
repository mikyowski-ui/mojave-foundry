"""sheet.py OUT.png IN.png...: the frames side by side, two per row, at half size."""
import struct
import sys
import zlib


def read_png(path):
    data = open(path, "rb").read()
    i, idat, w, h = 8, b"", 0, 0
    while i < len(data):
        n, = struct.unpack(">I", data[i:i + 4])
        tag, body = data[i + 4:i + 8], data[i + 8:i + 8 + n]
        if tag == b"IHDR":
            w, h = struct.unpack(">II", body[:8])
        elif tag == b"IDAT":
            idat += body
        i += 12 + n
    raw = zlib.decompress(idat)
    return w, h, [raw[y * (w * 3 + 1) + 1:(y + 1) * (w * 3 + 1)] for y in range(h)]


def main():
    out, files = sys.argv[1], sys.argv[2:]
    frames = [read_png(f) for f in files]
    w, h = 320, 240
    cols = 2
    rows = (len(frames) + cols - 1) // cols
    canvas = [bytearray(b"\xff" * (cols * w * 3)) for _ in range(rows * h)]
    for k, (fw, fh, px) in enumerate(frames):
        ox, oy = (k % cols) * w, (k // cols) * h
        for y in range(h):
            src = px[min(fh - 1, y * 2)]
            line = canvas[oy + y]
            for x in range(w):
                s = min(fw - 1, x * 2) * 3
                line[(ox + x) * 3:(ox + x) * 3 + 3] = src[s:s + 3]
    raw = b"".join(b"\x00" + bytes(r) for r in canvas)

    def chunk(tag, body):
        return struct.pack(">I", len(body)) + tag + body + struct.pack(">I", zlib.crc32(tag + body))

    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", cols * w, rows * h, 8, 2, 0, 0, 0))
    open(out, "wb").write(png + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))


if __name__ == "__main__":
    main()
