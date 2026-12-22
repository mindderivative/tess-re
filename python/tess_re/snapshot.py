"""PNG and PDF encoding for `Window.snapshot()` (0.5.4, #108): `png_bytes`, `write_png`,
`pdf_bytes` and `write_pdf`.

The engine returns raw RGBA8 pixels; this turns them into a PNG file, or pages of them into a
PDF, with the standard library alone (`zlib`), so reading or saving what a window drew needs no
imaging package.
"""

import struct
import zlib
from collections.abc import Sequence
from os import PathLike


def png_bytes(rgba: bytes, width: int, height: int) -> bytes:
    """A PNG file's bytes for straight-alpha RGBA8 pixels, top row first.

    Raises `ValueError` if `rgba` isn't `width * height * 4` bytes.
    """
    if width <= 0 or height <= 0:
        raise ValueError("png_bytes: width and height must be greater than 0")
    row = width * 4
    if len(rgba) != row * height:
        raise ValueError(
            f"png_bytes: expected {row * height} bytes for {width} x {height} RGBA, got {len(rgba)}"
        )
    # Each scanline is prefixed with its filter type: 0, none.
    raw = b"".join(b"\x00" + rgba[y * row : (y + 1) * row] for y in range(height))

    def chunk(kind: bytes, data: bytes) -> bytes:
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)  # 8-bit RGBA
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(raw, 6))
        + chunk(b"IEND", b"")
    )


def write_png(path: str | PathLike[str], rgba: bytes, width: int, height: int) -> None:
    """Writes straight-alpha RGBA8 pixels, as `Window.snapshot()` returns them,
    to `path` as a PNG."""
    data = png_bytes(rgba, width, height)
    with open(path, "wb") as out:
        out.write(data)


def _page_pixels(page: tuple[bytes, int, int], index: int) -> tuple[bytes, int, int]:
    try:
        rgba, width, height = page
    except (TypeError, ValueError):
        raise ValueError(
            f"pdf_bytes: page {index} must be (rgba, width, height), as Window.snapshot returns"
        ) from None
    if width <= 0 or height <= 0:
        raise ValueError(f"pdf_bytes: page {index} width and height must be greater than 0")
    if len(rgba) != width * height * 4:
        raise ValueError(
            f"pdf_bytes: page {index} expected {width * height * 4} bytes for {width} x {height} "
            f"RGBA, got {len(rgba)}"
        )
    return rgba, width, height


def _points(pixels: int, dpi: float) -> str:
    """A length in PDF points (1/72 inch) for `pixels` at `dpi`, as the shortest exact-enough
    decimal."""
    text = f"{pixels * 72.0 / dpi:.4f}".rstrip("0").rstrip(".")
    return text or "0"


def pdf_bytes(
    pages: Sequence[tuple[bytes, int, int]],
    dpi: float = 96.0,
    title: str | None = None,
) -> bytes:
    """A PDF file's bytes with one page for each `(rgba, width, height)` in `pages`, each page a
    single image the size of its pixels: what `Window.snapshot()` and `Window.snapshot_pages()`
    return, so `pdf_bytes(window.snapshot_pages(node, 1100))` prints a long node.

    `dpi` is how many of the pixels make an inch (default 96, a scale 1 snapshot; pass `192` for
    one taken at `scale=2`): a page is `width * 72 / dpi` points wide. Alpha is kept as the
    image's soft mask, so clear pixels print as paper. The pages are pictures: the text on them
    is not selectable or read by a screen reader, and `title` (shown by viewers) is the only
    text in the file. The same pages give the same bytes: nothing in the file is a date or an id.

    Raises `ValueError` for no pages, a page that is not `(rgba, width, height)` with
    `width * height * 4` bytes, or a `dpi` that is not greater than 0.
    """
    if not pages:
        raise ValueError("pdf_bytes: needs at least one page")
    if not dpi > 0 or dpi == float("inf"):
        raise ValueError("pdf_bytes: dpi must be a number greater than 0")

    objects: list[bytes] = []  # object n (1-based) is objects[n - 1]

    def add(body: bytes) -> int:
        objects.append(body)
        return len(objects)

    def stream(entries: str, data: bytes) -> bytes:
        return f"<< {entries} /Length {len(data)} >>\nstream\n".encode() + data + b"\nendstream"

    catalog = add(b"")  # 1, filled in below
    tree = add(b"")  # 2
    info = add(b"")  # 3
    kids: list[int] = []
    for index, page in enumerate(pages):
        rgba, width, height = _page_pixels(page, index)
        rgb = bytearray(width * height * 3)
        rgb[0::3] = rgba[0::4]
        rgb[1::3] = rgba[1::4]
        rgb[2::3] = rgba[2::4]
        alpha = rgba[3::4]
        image = (
            f"/Type /XObject /Subtype /Image /Width {width} /Height {height} "
            "/ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode"
        )
        if alpha.count(255) != len(alpha):
            mask = add(
                stream(
                    f"/Type /XObject /Subtype /Image /Width {width} /Height {height} "
                    "/ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode",
                    zlib.compress(alpha, 6),
                )
            )
            image += f" /SMask {mask} 0 R"
        picture = add(stream(image, zlib.compress(bytes(rgb), 6)))
        w, h = _points(width, dpi), _points(height, dpi)
        content = add(stream("", f"q {w} 0 0 {h} 0 0 cm /Im0 Do Q".encode()))
        kids.append(
            add(
                (
                    f"<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 {w} {h}] "
                    f"/Resources << /XObject << /Im0 {picture} 0 R >> >> /Contents {content} 0 R >>"
                ).encode()
            )
        )
    objects[catalog - 1] = f"<< /Type /Catalog /Pages {tree} 0 R >>".encode()
    refs = " ".join(f"{k} 0 R" for k in kids)
    objects[tree - 1] = f"<< /Type /Pages /Kids [{refs}] /Count {len(kids)} >>".encode()
    entries = "/Producer (tess_re)"
    if title is not None:
        # UTF-16BE with a byte order mark, hex: any text, with nothing to escape.
        title_hex = ("\N{ZERO WIDTH NO-BREAK SPACE}" + title).encode("utf-16-be").hex().upper()
        entries += f" /Title <{title_hex}>"
    objects[info - 1] = f"<< {entries} >>".encode()

    out = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for number, body in enumerate(objects, start=1):
        offsets.append(len(out))
        out += f"{number} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objects) + 1}\n".encode() + b"0000000000 65535 f \n"
    for offset in offsets:
        out += f"{offset:010d} 00000 n \n".encode()
    out += (
        f"trailer\n<< /Size {len(objects) + 1} /Root {catalog} 0 R /Info {info} 0 R >>\n"
        f"startxref\n{xref}\n%%EOF\n"
    ).encode()
    return bytes(out)


def write_pdf(
    path: str | PathLike[str],
    pages: Sequence[tuple[bytes, int, int]],
    dpi: float = 96.0,
    title: str | None = None,
) -> None:
    """Writes `pages` (what `Window.snapshot()` and `Window.snapshot_pages()` return) to `path`
    as a PDF, one image per page. See `pdf_bytes`."""
    data = pdf_bytes(pages, dpi, title)
    with open(path, "wb") as out:
        out.write(data)
