#!/usr/bin/env python3
"""Exercise tools/extract_gsp_boot_ucode.py on synthetic RM objects built with the real assembler.

The open RM object keeps `<archive>_BINDATA_LABEL_*_data` names; the proprietary one renames every
local to `_nvNNNNNNrm`. Both are packed into a makeself-style .run so the --run path, its MD5 check,
the kernel-open fallback and the byte-for-byte cross-check are all covered without NVIDIA files.
"""
import hashlib
import importlib.util
import io
import struct
import subprocess
import tarfile
import tempfile
import unittest
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("extract", ROOT / "tools/extract_gsp_boot_ucode.py")
ext = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ext)


def deflate(raw: bytes) -> bytes:
    """NVIDIA's compressed bindata: raw deflate followed by the gzip trailer (CRC32, ISIZE)."""
    c = zlib.compressobj(9, zlib.DEFLATED, -zlib.MAX_WBITS)
    return c.compress(raw) + c.flush() + struct.pack("<II", zlib.crc32(raw), len(raw))


def pad8(data: bytes) -> bytes:
    """620.x declares each bindata array as NvU64[]: zero-filled up to a multiple of 8 bytes."""
    return data + b"\0" * (-len(data) % 8)


def blob(tag: str, n: int) -> bytes:
    return (hashlib.sha256(tag.encode()).digest() * (n // 32 + 1))[:n]


def ad102_symbols() -> dict[str, bytes]:
    spec_ = ext.CHIPS["ad102"]
    syms = {
        f"{spec_['bootloader']}_BINDATA_LABEL_UCODE_DESC_PROD_data": deflate(blob("desc", 84)),
        f"{spec_['bootloader']}_BINDATA_LABEL_UCODE_IMAGE_PROD_data": deflate(blob("bl", 4096)),
    }
    for key in ("booter_load", "booter_unload", "scrubber"):
        p = spec_[key]
        syms.update(
            {
                f"{p}_BINDATA_LABEL_NUM_SIGS_data": struct.pack("<I", 2),
                f"{p}_BINDATA_LABEL_SIG_PROD_data": blob(p + "sig", 768),
                f"{p}_BINDATA_LABEL_PATCH_LOC_data": struct.pack("<I", 0x10),
                f"{p}_BINDATA_LABEL_PATCH_SIG_data": struct.pack("<I", 0),
                f"{p}_BINDATA_LABEL_PATCH_META_data": struct.pack("<3I", 1, 2, 3),
                f"{p}_BINDATA_LABEL_HEADER_PROD_data": deflate(blob(p + "hdr", 36)),
                f"{p}_BINDATA_LABEL_IMAGE_PROD_data": deflate(blob(p + "img", 2048)),
            }
        )
    return syms


def assemble(path: Path, syms: dict[str, bytes], rename: bool) -> None:
    lines = ['.section .rodata,"a"']
    for i, (name, data) in enumerate(syms.items()):
        label = f"_nv{i:06d}rm" if rename else name
        body = ",".join(str(b) for b in data)
        lines += [f".type {label},@object", f".size {label},{len(data)}", f"{label}:", f".byte {body}"]
    src = path.with_suffix(".s")
    src.write_text("\n".join(lines) + "\n")
    subprocess.run(["as", "--64", "-o", str(path), str(src)], check=True)


def make_run(path: Path, members: dict[str, bytes], corrupt: bool = False) -> None:
    tar_bytes = io.BytesIO()
    with tarfile.open(fileobj=tar_bytes, mode="w") as tar:
        for name, data in members.items():
            info = tarfile.TarInfo("./" + name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    payload = subprocess.run(
        ["zstd", "-qc"], input=tar_bytes.getvalue(), capture_output=True, check=True
    ).stdout
    # 6-line header; payload starts at line 7 (`tail -n +7`). MD5 covers `tail -n +4`.
    tail_lines = b"label=test\nscript=./nvidia-installer\nexit 0\n"
    md5 = hashlib.md5(tail_lines + payload).hexdigest()
    if corrupt:
        payload = payload[:-1] + bytes([payload[-1] ^ 1])
    head = f"#!/bin/sh\nskip=7\nMD5={md5}\n".encode()
    path.write_bytes(head + tail_lines + payload)


class ExtractGspBootUcodeTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.syms = ad102_symbols()
        pkg = self.root / "pkg"
        (pkg / "kernel/nvidia").mkdir(parents=True)
        (pkg / "kernel-open/nvidia").mkdir(parents=True)
        self.closed = pkg / "kernel/nvidia/nv-kernel.o_binary"
        self.open = pkg / "kernel-open/nvidia/nv-kernel.o_binary"
        assemble(self.closed, self.syms, rename=True)
        assemble(self.open, self.syms, rename=False)

    def expected(self) -> dict[str, bytes]:
        return ext.build_chip(ext.parse_elf64_rodata_and_syms(self.open), "ad102", "580")

    def test_obfuscation_detection(self):
        self.assertTrue(ext.is_obfuscated(ext.parse_elf64_rodata_and_syms(self.closed)[2]))
        self.assertFalse(ext.is_obfuscated(ext.parse_elf64_rodata_and_syms(self.open)[2]))

    def test_open_object_layout(self):
        out = self.expected()
        self.assertEqual(
            sorted(out),
            ["booter_load-580.bin", "booter_unload-580.bin", "bootloader-580.bin", "scrubber-580.bin"],
        )
        magic, ver, total, hdr_off, data_off, size = struct.unpack_from("<6I", out["bootloader-580.bin"])
        self.assertEqual((magic, ver, hdr_off, data_off, size), (0x10DE, 1, 0x18, 0x18 + 84, 4096))
        hs = struct.unpack_from("<9I", out["scrubber-580.bin"], 0x18)
        self.assertEqual(hs, (60, 768, 828, 832, 836, 12, 848, 852, 36))

    def test_closed_object_falls_back_to_kernel_open_sibling(self):
        rm = ext.load_symbolic_rm(self.closed)
        self.assertEqual(ext.build_chip(rm, "ad102", "580"), self.expected())

    def test_closed_object_alone_is_refused(self):
        lone = self.root / "lone.o"
        lone.write_bytes(self.closed.read_bytes())
        with self.assertRaises(ext.ObfuscatedObjectError):
            ext.load_symbolic_rm(lone)

    def test_cross_check(self):
        rm = ext.parse_elf64_rodata_and_syms(self.open)
        self.assertEqual(ext.cross_check_closed(rm, "ad102", self.closed.read_bytes()), 11)
        with self.assertRaises(ValueError):
            ext.cross_check_closed(rm, "ad102", b"\0" * 4096)

    def test_run_package(self):
        run = self.root / "NVIDIA-test.run"
        make_run(run, {ext.CLOSED_RM_MEMBER: self.closed.read_bytes(), ext.OPEN_RM_MEMBER: self.open.read_bytes()})
        got = ext.read_run_members(run, (ext.OPEN_RM_MEMBER, ext.CLOSED_RM_MEMBER))
        self.assertEqual(got[ext.OPEN_RM_MEMBER], self.open.read_bytes())
        out_dir = self.root / "fw"
        r = subprocess.run(
            ["python3", "-I", str(ROOT / "tools/extract_gsp_boot_ucode.py"), "--run", str(run), "--out-dir", str(out_dir)],
            capture_output=True,
            text=True,
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("11 image/signature blobs found byte-identical", r.stdout)
        for name, data in self.expected().items():
            self.assertEqual((out_dir / "ad102/gsp" / name).read_bytes(), data)

    def test_620_padded_arrays_give_the_same_files(self):
        padded = self.root / "padded.o"
        assemble(padded, {k: pad8(v) for k, v in self.syms.items()}, rename=False)
        self.assertEqual(
            ext.build_chip(ext.parse_elf64_rodata_and_syms(padded), "ad102", "580"), self.expected()
        )

    def test_bad_trailer_or_padding_is_rejected(self):
        name = f"{ext.CHIPS['ad102']['bootloader']}_BINDATA_LABEL_UCODE_DESC_PROD_data"
        good = self.syms[name]
        for bad in (
            good[:-8] + bytes([good[-8] ^ 1]) + good[-7:],  # CRC32 off by one bit
            good[:-8],  # no trailer
            good + b"\0" * 8,  # a whole extra word: not NvU64 padding
            pad8(good) + b"\1",  # nonzero after the padding
        ):
            obj = self.root / "bad.o"
            assemble(obj, {**self.syms, name: bad}, rename=False)
            with self.assertRaises(ValueError):
                ext.build_chip(ext.parse_elf64_rodata_and_syms(obj), "ad102", "580")
        obj = self.root / "badpad.o"
        num_sigs = f"{ext.CHIPS['ad102']['booter_load']}_BINDATA_LABEL_NUM_SIGS_data"
        assemble(obj, {**self.syms, num_sigs: struct.pack("<II", 2, 7)}, rename=False)
        with self.assertRaises(ValueError):
            ext.build_chip(ext.parse_elf64_rodata_and_syms(obj), "ad102", "580")

    def test_corrupt_run_is_rejected(self):
        run = self.root / "bad.run"
        make_run(run, {ext.OPEN_RM_MEMBER: self.open.read_bytes()}, corrupt=True)
        with self.assertRaisesRegex(ValueError, "MD5"):
            ext.read_run_members(run, (ext.OPEN_RM_MEMBER,))


if __name__ == "__main__":
    unittest.main()
