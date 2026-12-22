"""A node taller than the window in one snapshot, a node cut into pages, and the PDF of the pages
(`Window.snapshot(node=...)`, `Window.snapshot_pages`, `tess_re.pdf_bytes`, `tess_re.write_pdf`)."""

import re
import zlib

import pytest

import tess_re
from tess_re import Window

BAND = 50  # the height of one band of the page
BANDS = 8  # the page is 8 bands, 400 rows
PAGE_W = 60


def band_color(i):
    return (30 * i + 20, 10, 255 - 30 * i, 255)


def pixel(shot, x, y):
    rgba, width, _ = shot
    i = (y * width + x) * 4
    return tuple(rgba[i : i + 4])


def document_window():
    """An 80 x 50 window holding a 60 x 400 "page" of eight 50-row bands, far taller than it."""
    window = Window(width=80, height=50)
    window.root.set(padding=0, gap=0, fill=(0x10, 0x20, 0x30, 255))
    page = window.create("box", width=PAGE_W, height=BAND * BANDS, x=10, y=0, position="absolute")
    window.root.add_child(page)
    for i in range(BANDS):
        band = window.create(
            "box", width=PAGE_W, height=BAND, x=0, y=BAND * i, position="absolute",
            fill=band_color(i),
        )
        page.add_child(band)
    return window, page


def test_a_node_taller_than_the_window_is_one_image_at_its_own_size():
    window, page = document_window()
    shot = window.snapshot(node=page)
    assert (shot[1], shot[2]) == (PAGE_W, BAND * BANDS)
    assert len(shot[0]) == PAGE_W * BAND * BANDS * 4
    # The node is the whole picture: its corner is the image's, and what lies far below the
    # 50 rows of the window is there.
    for i in range(BANDS):
        assert pixel(shot, 0, BAND * i) == band_color(i)
        assert pixel(shot, PAGE_W - 1, BAND * i + BAND - 1) == band_color(i)


def test_a_node_snapshot_is_the_same_pixels_the_window_draws_for_it():
    window, page = document_window()
    node_shot = window.snapshot(node=page)
    # The same node, as part of a window tall enough to show all of it.
    full = window.snapshot(width=80, height=BAND * BANDS)
    rows = []
    for y in range(BAND * BANDS):
        start = (y * 80 + 10) * 4
        rows.append(full[0][start : start + PAGE_W * 4])
    assert node_shot[0] == b"".join(rows)


def test_a_node_snapshot_follows_the_scale_and_leaves_the_window_as_it_was():
    window, page = document_window()
    shot = window.snapshot(node=page, scale=2.0)
    assert (shot[1], shot[2]) == (PAGE_W * 2, BAND * BANDS * 2)
    assert pixel(shot, 3, 3) == band_color(0)
    assert pixel(shot, 3, BAND * 2 * 3 + 3) == band_color(3)
    assert (window.get("width"), window.get("height")) == (80, 50)
    assert window.snapshot(node=page) == window.snapshot(node=page)


def test_a_node_snapshot_can_lay_the_window_out_at_another_width():
    window, page = document_window()
    page.set(width=150)
    shot = window.snapshot(node=page, width=200)
    assert (shot[1], shot[2]) == (150, BAND * BANDS)
    assert (window.get("width"), window.get("height")) == (80, 50)


def test_a_node_snapshot_refuses_a_height_and_a_foreign_node():
    window, page = document_window()
    with pytest.raises(ValueError, match="height"):
        window.snapshot(node=page, height=100)
    _, foreign = document_window()
    with pytest.raises(ValueError, match="another window"):
        window.snapshot(node=foreign)
    with pytest.raises(ValueError, match="another window"):
        window.snapshot_pages(foreign, 100)


@pytest.mark.parametrize("page_height", [0, -5, float("nan"), float("inf")])
def test_a_bad_page_height_is_a_value_error(page_height):
    window, page = document_window()
    with pytest.raises(ValueError, match="page_height"):
        window.snapshot_pages(page, page_height)


def test_pages_end_between_bands_and_are_all_the_same_size():
    window, page = document_window()
    # 120 rows a page: 100 rows (two bands) fit, the third band would straddle the limit and
    # moves whole to the next page.
    pages = window.snapshot_pages(page, 120)
    assert len(pages) == 4
    for n, shot in enumerate(pages):
        assert (shot[1], shot[2]) == (PAGE_W, 120), n
        assert len(shot[0]) == PAGE_W * 120 * 4
        # Page n starts with band 2n and shows two whole bands.
        assert pixel(shot, 5, 0) == band_color(2 * n)
        assert pixel(shot, 5, 49) == band_color(2 * n)
        assert pixel(shot, 5, 50) == band_color(2 * n + 1)
        assert pixel(shot, 5, 99) == band_color(2 * n + 1)
        # Below the content the page is clear.
        assert pixel(shot, 5, 100) == (0, 0, 0, 0)
        assert pixel(shot, 5, 119) == (0, 0, 0, 0)


def test_the_pages_together_are_the_node():
    window, page = document_window()
    whole = window.snapshot(node=page)
    pages = window.snapshot_pages(page, 120)
    stitched = b"".join(shot[0][: 100 * PAGE_W * 4] for shot in pages)
    assert stitched == whole[0]


def test_a_node_that_fits_one_page_is_one_page_and_scale_multiplies_it():
    window, page = document_window()
    one = window.snapshot_pages(page, 1000)
    assert len(one) == 1
    assert (one[0][1], one[0][2]) == (PAGE_W, 1000)
    assert pixel(one[0], 5, BAND * BANDS - 1) == band_color(BANDS - 1)
    assert pixel(one[0], 5, BAND * BANDS) == (0, 0, 0, 0)
    doubled = window.snapshot_pages(page, 120, scale=2.0)
    assert len(doubled) == 4
    assert (doubled[0][1], doubled[0][2]) == (PAGE_W * 2, 240)


def test_a_block_with_nothing_to_break_at_is_cut_at_the_last_row():
    window = Window(width=80, height=50)
    window.root.set(padding=0, gap=0)
    solid = window.create(
        "box", width=40, height=250, x=0, y=0, position="absolute", fill=(255, 0, 0, 255)
    )
    window.root.add_child(solid)
    pages = window.snapshot_pages(solid, 100)
    assert [(p[1], p[2]) for p in pages] == [(40, 100)] * 3
    assert pixel(pages[0], 0, 99) == (255, 0, 0, 255)
    assert pixel(pages[1], 0, 99) == (255, 0, 0, 255)
    # The last page has the remaining 50 rows, then clear.
    assert pixel(pages[2], 0, 49) == (255, 0, 0, 255)
    assert pixel(pages[2], 0, 50) == (0, 0, 0, 0)


def test_a_block_taller_than_a_page_is_cut_between_its_own_children():
    window = Window(width=80, height=50)
    window.root.set(padding=0, gap=0)
    outer = window.create("box", width=40, height=300, x=0, y=0, position="absolute")
    window.root.add_child(outer)
    # Three children of 70, 80 and 150 rows inside the one 300-row block.
    for i, (top, height) in enumerate([(0, 70), (70, 80), (150, 150)]):
        outer.add_child(
            window.create(
                "box", width=40, height=height, x=0, y=top, position="absolute",
                fill=band_color(i * 3),
            )
        )
    pages = window.snapshot_pages(outer, 100)
    # 70 (the first child's end) rather than 100 mid-way through the second; then 150 (the
    # second child's end), then hard breaks through the 150-row child.
    assert pixel(pages[0], 0, 69) == band_color(0)
    assert pixel(pages[0], 0, 70) == (0, 0, 0, 0)
    assert pixel(pages[1], 0, 0) == band_color(3)
    assert pixel(pages[1], 0, 79) == band_color(3)
    assert pixel(pages[1], 0, 80) == (0, 0, 0, 0)
    assert pixel(pages[2], 0, 0) == band_color(6)


# --- the PDF ---


def parse_pdf(data):
    """The objects of a PDF made by `pdf_bytes`, checked on the way: header, cross-reference table
    offsets, trailer. Returns `({number: (dictionary text, stream bytes or None)}, trailer text)`."""
    assert data.startswith(b"%PDF-1.4\n") and data.endswith(b"%%EOF\n")
    start = int(re.search(rb"startxref\n(\d+)\n%%EOF\n$", data).group(1))
    assert data[start : start + 5] == b"xref\n"
    header = re.match(rb"xref\n0 (\d+)\n", data[start:])
    count = int(header.group(1))
    table = data[start + header.end() : start + header.end() + 20 * count]
    entries = [table[i * 20 : (i + 1) * 20] for i in range(count)]
    assert entries[0] == b"0000000000 65535 f \n"
    offsets = []
    for number, entry in enumerate(entries[1:], start=1):
        assert re.fullmatch(rb"\d{10} 00000 n \n", entry), entry
        offset = int(entry[:10])
        assert data[offset:].startswith(f"{number} 0 obj\n".encode()), number
        offsets.append(offset)
    objects = {}
    bounds = offsets + [start]
    for number, (a, b) in enumerate(zip(bounds, bounds[1:]), start=1):
        body = data[a:b][len(f"{number} 0 obj\n") :]
        assert body.endswith(b"\nendobj\n")
        body = body[: -len(b"\nendobj\n")]
        if b"\nstream\n" in body:
            head, rest = body.split(b"\nstream\n", 1)
            assert rest.endswith(b"\nendstream")
            payload = rest[: -len(b"\nendstream")]
            length = int(re.search(rb"/Length (\d+)", head).group(1))
            assert length == len(payload)
            objects[number] = (head.decode(), payload)
        else:
            objects[number] = (body.decode(), None)
    return objects, data[start:].decode("latin-1")


def solid_page(width, height, rgba):
    return (bytes(rgba) * (width * height), width, height)


def test_a_pdf_has_one_page_for_each_image_with_the_size_of_its_pixels():
    pages = [solid_page(96, 48, (255, 0, 0, 255)), solid_page(192, 96, (0, 0, 255, 255))]
    objects, trailer = parse_pdf(tess_re.pdf_bytes(pages))
    boxes = [
        re.search(r"/MediaBox \[0 0 ([\d.]+) ([\d.]+)\]", text).groups()
        for text, _ in objects.values()
        if "/Type /Page " in text
    ]
    # 96 dpi: 96 pixels are 72 points.
    assert boxes == [("72", "36"), ("144", "72")]
    assert "/Count 2" in "".join(text for text, _ in objects.values())
    assert "/Root 1 0 R" in trailer and f"/Size {len(objects) + 1}" in trailer


def test_dpi_sets_the_page_size_and_the_title_is_text_in_the_file():
    shot = solid_page(192, 96, (1, 2, 3, 255))
    objects, _ = parse_pdf(tess_re.pdf_bytes([shot], dpi=192, title="Résumé"))
    page = next(text for text, _ in objects.values() if "/Type /Page " in text)
    assert "/MediaBox [0 0 72 36]" in page
    info = next(text for text, _ in objects.values() if "/Producer" in text)
    title = re.search(r"/Title <([0-9A-F]+)>", info).group(1)
    assert bytes.fromhex(title).decode("utf-16-be") == "\ufeffRésumé"


def test_a_pdfs_image_holds_the_pixels_and_alpha_is_a_soft_mask():
    rgba = bytes([255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 0, 9, 8, 7, 255])
    objects, _ = parse_pdf(tess_re.pdf_bytes([(rgba, 2, 2)]))
    images = [(text, data) for text, data in objects.values() if "/Subtype /Image" in text]
    rgb_text, rgb = next((t, d) for t, d in images if "/DeviceRGB" in t)
    gray = next(d for t, d in images if "/DeviceGray" in t)
    assert zlib.decompress(rgb) == bytes([255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 8, 7])
    assert zlib.decompress(gray) == bytes([255, 128, 0, 255])
    assert "/SMask" in rgb_text


def test_an_opaque_page_has_no_soft_mask():
    objects, _ = parse_pdf(tess_re.pdf_bytes([solid_page(4, 4, (1, 2, 3, 255))]))
    assert not any("/DeviceGray" in text for text, _ in objects.values())


def test_the_same_pages_give_the_same_file():
    pages = [solid_page(10, 10, (1, 2, 3, 200))]
    assert tess_re.pdf_bytes(pages) == tess_re.pdf_bytes(pages)


def test_pdf_bytes_checks_its_input():
    with pytest.raises(ValueError, match="at least one page"):
        tess_re.pdf_bytes([])
    with pytest.raises(ValueError, match="expected 16 bytes"):
        tess_re.pdf_bytes([(b"\x00" * 15, 2, 2)])
    with pytest.raises(ValueError, match="greater than 0"):
        tess_re.pdf_bytes([(b"", 0, 1)])
    with pytest.raises(ValueError, match="rgba, width, height"):
        tess_re.pdf_bytes([(b"\x00" * 16, 2)])
    for dpi in (0, -1, float("nan"), float("inf")):
        with pytest.raises(ValueError, match="dpi"):
            tess_re.pdf_bytes([solid_page(2, 2, (0, 0, 0, 255))], dpi=dpi)


def test_the_pages_of_a_node_make_a_pdf_whose_images_are_the_pages(tmp_path):
    window, page = document_window()
    pages = window.snapshot_pages(page, 120)
    path = tmp_path / "doc.pdf"
    tess_re.write_pdf(path, pages, title="Document")
    objects, _ = parse_pdf(path.read_bytes())
    sheets = [text for text, _ in objects.values() if "/Type /Page " in text]
    assert len(sheets) == 4
    assert all("/MediaBox [0 0 45 90]" in text for text in sheets)  # 60 x 120 px at 96 dpi
    images = [
        zlib.decompress(data)
        for text, data in objects.values()
        if "/DeviceRGB" in text and data is not None
    ]
    assert len(images) == 4
    for shot, rgb in zip(pages, images, strict=True):
        assert rgb == b"".join(shot[0][i : i + 3] for i in range(0, len(shot[0]), 4))
