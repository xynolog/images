"""P1's spike: the Python reader's dump, in the shape src/main.rs writes.

The reader is images' own smelter/src/xynolog_smelter/pdfium.py, unmodified,
and the text is its anchoring.anchor_runs. The raw level is pypdfium2's raw
calls on the same text page, made on the reader's own PDFium thread.

Usage: python -P dump.py <documents dir> <out.json>

Every float is written as its IEEE-754 bits, so two dumps are equal only if
every number is.
"""

import asyncio
import ctypes
import hashlib
import json
import struct
import sys
from pathlib import Path

from xynolog_smelter import pdfium as reader_module
from xynolog_smelter.anchoring import anchor_runs
from xynolog_smelter.pdf_reader import PdfEncrypted, PdfUnreadable


def bits(value):
    return struct.pack(">d", float(value)).hex()


def raw_pages(content, pages):
    import pypdfium2 as pdfium
    import pypdfium2.raw as c

    document = pdfium.PdfDocument(content)
    document.init_forms()
    dumped = []
    for index in range(pages):
        try:
            page = document.get_page(index)
            try:
                text = page.get_textpage()
                try:
                    count = text.count_chars()
                    chars = []
                    for i in range(count):
                        code = c.FPDFText_GetUnicode(text.raw, i)
                        x, y = ctypes.c_double(), ctypes.c_double()
                        origin_ok = c.FPDFText_GetCharOrigin(text.raw, i, ctypes.byref(x), ctypes.byref(y))
                        rect = c.FS_RECTF()
                        box_ok = c.FPDFText_GetLooseCharBox(text.raw, i, rect)
                        size = c.FPDFText_GetFontSize(text.raw, i)
                        m = c.FS_MATRIX()
                        matrix_ok = c.FPDFText_GetMatrix(text.raw, i, m)
                        chars.append(
                            {
                                "code": code,
                                "origin_ok": origin_ok,
                                "x": bits(x.value),
                                "y": bits(y.value),
                                "box_ok": box_ok,
                                "box": [bits(rect.left), bits(rect.bottom), bits(rect.right), bits(rect.top)],
                                "size": bits(size),
                                "matrix_ok": matrix_ok,
                                "matrix": [bits(m.a), bits(m.b), bits(m.c), bits(m.d), bits(m.e), bits(m.f)],
                            }
                        )
                    dumped.append({"count": count, "chars": chars})
                finally:
                    text.close()
            finally:
                page.close()
        except pdfium.PdfiumError:
            dumped.append({"error": "PdfUnreadable"})
    document.close()
    return dumped


def run_json(run):
    return {
        "text": run.text,
        "x": bits(run.x),
        "y": bits(run.y),
        "width": bits(run.width),
        "height": bits(run.height),
        "ends_line": run.ends_line,
    }


async def dump_document(reader, name, content):
    entry = {"name": name, "sha256": hashlib.sha256(content).hexdigest()}
    try:
        document = await reader.open(content)
    except PdfEncrypted:
        entry["open"] = {"error": "PdfEncrypted"}
        return entry
    except PdfUnreadable:
        entry["open"] = {"error": "PdfUnreadable"}
        return entry
    pages = document.page_count()
    entry["open"] = {"pages": pages}
    entry["raw"] = await reader_module._on_thread(lambda: raw_pages(content, pages))
    page_runs, anchored_pages, layer, page_images = [], [], [], []
    for number in range(1, pages + 1):
        try:
            runs = await document.runs(number)
        except PdfUnreadable:
            page_runs.append({"error": "PdfUnreadable"})
            anchored_pages.append({"error": "PdfUnreadable"})
        else:
            anchored = anchor_runs(runs, number)
            layer.append(f"{anchored.text}\n")
            page_runs.append([run_json(run) for run in runs])
            anchored_pages.append(
                {
                    "text": anchored.text,
                    "items": [
                        [item.start, item.end, item.page, bits(item.x), bits(item.y), bits(item.width), bits(item.height)]
                        for item in anchored.items
                    ],
                }
            )
        try:
            images = []
            for image in await document.placed_images(number):
                pixels = await document.decode(number, image)
                images.append(
                    {
                        "index": image.index,
                        "width": image.width,
                        "height": image.height,
                        "matrix": [bits(value) for value in image.matrix],
                        "pixels": None
                        if pixels is None
                        else {"width": pixels.width, "height": pixels.height, "sha256": hashlib.sha256(pixels.rgb).hexdigest()},
                    }
                )
            page_images.append(images)
        except PdfUnreadable:
            page_images.append({"error": "PdfUnreadable"})
    entry["runs"] = page_runs
    entry["anchored"] = anchored_pages
    entry["text"] = "".join(layer)
    try:
        entry["fields"] = [
            {
                "name": field.name,
                "value": field.value,
                "page": field.page,
                "x": bits(field.x),
                "y": bits(field.y),
                "width": bits(field.width),
                "height": bits(field.height),
            }
            for field in await document.form_fields()
        ]
    except PdfUnreadable:
        entry["fields"] = {"error": "PdfUnreadable"}
    entry["images"] = page_images
    await document.close()
    return entry


async def main(documents, out):
    reader = reader_module.PdfiumReader()
    print(f"python: stamp {await reader.stamp()}")
    import pypdfium2_raw

    print(f"python: PDFium from {Path(pypdfium2_raw.__file__).parent / 'libpdfium.so'}")
    names = sorted(path.name for path in documents.iterdir())
    dumped = [await dump_document(reader, name, (documents / name).read_bytes()) for name in names]
    out.write_text(json.dumps({"documents": dumped}, sort_keys=True, separators=(",", ":"), ensure_ascii=False), encoding="utf-8")
    print(f"python: dumped {len(names)} documents to {out}")


asyncio.run(main(Path(sys.argv[1]), Path(sys.argv[2])))
