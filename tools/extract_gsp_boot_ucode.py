#!/usr/bin/env python3
"""Extract 580.x GSP-RM boot ucode from nv-kernel.o_binary into linux-firmware nvfw_bin_hdr files.

Produces standard nouveau / linux-firmware layout files under <output-dir>/<chip>/gsp/:
  - bootloader-580.bin    (nvfw_bin_hdr + RM_RISCV_UCODE_DESC + RISC-V image)
  - booter_load-580.bin   (nvfw_bin_hdr + nvfw_hs_header_v2 + sigs/meta/load_hdr + image)
  - booter_unload-580.bin (nvfw_bin_hdr + nvfw_hs_header_v2 + sigs/meta/load_hdr + image)
  - scrubber-580.bin      (AD10x only: ksec2BinArchiveSecurescrubUcode_AD10X)

The blobs are located by their bindata symbol names, which only the open RM object
(`kernel-open/nvidia/nv-kernel.o_binary`) keeps. The proprietary object
(`kernel/nvidia/nv-kernel.o_binary`) carries byte-identical blobs but renames every local
symbol to `_nvNNNNNNrm`, so it cannot be searched by name. When given the proprietary object,
the tool falls back to a `kernel-open` sibling, and otherwise says which file to pass.
Currently supports Ampere (`ga102`) and Ada (`ad102`); Hopper and Blackwell bootloaders are
out of scope. Nothing is written unless every file of every requested chip was built, and each
file is replaced atomically.

Usage, straight from the NVIDIA .run package (read as data, never executed; its built-in MD5
is checked, the open object is used for extraction and every image/signature blob is
cross-checked byte-for-byte against the proprietary object in the same package):
  python3 tools/extract_gsp_boot_ucode.py \\
      --run NVIDIA-Linux-x86_64-580.178.04.run --chip ad102 --out-dir /lib/firmware/nvidia

Or from an unpacked RM object:
  python3 tools/extract_gsp_boot_ucode.py \\
      --rm-object /usr/src/nvidia-580.178.04/nvidia/nv-kernel.o_binary \\
      [--closed-object <proprietary nv-kernel.o_binary>] \\
      --chip ad102 --out-dir /lib/firmware/nvidia
"""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import struct
import subprocess
import sys
import tarfile
import tempfile
import zlib
from pathlib import Path

ELF_MAGIC = b"\x7fELF"
SHT_SYMTAB = 2
SHT_SYMTAB_SHNDX = 18
SHN_XINDEX = 0xFFFF
MAX_HS_SIG_COUNT = 64


def align_up(val: int, align: int) -> int:
    return (val + align - 1) & ~(align - 1)


OPEN_RM_MEMBER = "kernel-open/nvidia/nv-kernel.o_binary"
CLOSED_RM_MEMBER = "kernel/nvidia/nv-kernel.o_binary"
OBFUSCATED_SYM = re.compile(r"^_nv\d{6}rm$")

RmObject = tuple[bytes, int, int, dict[str, tuple[int, int]]]


class ObfuscatedObjectError(KeyError):
    """The RM object's local symbols are renamed (`_nvNNNNNNrm`), so bindata names are absent."""


def _check_slice(data_len: int, offset: int, size: int, label: str) -> None:
    if offset < 0 or size < 0 or offset + size > data_len:
        raise ValueError(f"{label} out of bounds (offset={offset}, size={size}, file_len={data_len})")


def parse_elf64_rodata_and_syms(path: Path | str, data: bytes | None = None) -> RmObject:
    if data is None:
        data = Path(path).read_bytes()
    data_len = len(data)
    if data_len < 64 or data[:4] != ELF_MAGIC or data[4] != 2 or data[5] != 1:
        raise ValueError(f"{path} is not a little-endian ELF64 object")

    e_shoff = struct.unpack_from("<Q", data, 40)[0]
    e_shentsize, e_shnum, e_shstrndx = struct.unpack_from("<HHH", data, 58)
    if e_shoff == 0 or e_shentsize < 64:
        raise ValueError(f"{path} has invalid section header table (shoff={e_shoff}, shentsize={e_shentsize})")
    _check_slice(data_len, e_shoff, e_shentsize, "section header 0")

    sh0_name, sh0_type, _sh0_flags, _sh0_addr, sh0_offset, sh0_size, sh0_link = struct.unpack_from(
        "<IIQQQQI", data, e_shoff
    )
    shnum = sh0_size if e_shnum == 0 else e_shnum
    shstrndx = sh0_link if e_shstrndx == SHN_XINDEX else e_shstrndx
    if shnum == 0:
        raise ValueError(f"{path} has no ELF sections")
    _check_slice(data_len, e_shoff, shnum * e_shentsize, "section header table")
    if shstrndx >= shnum:
        raise ValueError(f"{path} has out-of-range shstrndx={shstrndx} (shnum={shnum})")

    sections: list[tuple[int, int, int, int, int]] = []
    for i in range(shnum):
        off = e_shoff + i * e_shentsize
        sh_name, sh_type, _flags, _addr, sh_offset, sh_size, sh_link = struct.unpack_from(
            "<IIQQQQI", data, off
        )
        sections.append((sh_name, sh_type, sh_offset, sh_size, sh_link))

    _, _, shstr_off, shstr_size, _ = sections[shstrndx]
    _check_slice(data_len, shstr_off, shstr_size, "shstrtab")

    def read_cstr(table_off: int, table_size: int, idx: int, label: str) -> str:
        if idx >= table_size:
            raise ValueError(f"{path}: {label} index {idx} out of bounds (size={table_size})")
        start = table_off + idx
        limit = table_off + table_size
        end = data.find(b"\x00", start, limit)
        if end < 0:
            raise ValueError(f"{path}: unterminated string in {label} at offset {idx}")
        return data[start:end].decode("ascii", errors="replace")

    rodata_idx = None
    rodata_off = None
    rodata_size = None
    symtab_sec = None
    symtab_idx = None
    shndx_by_link: dict[int, tuple[int, int]] = {}
    for idx, (sh_name, sh_type, sh_offset, sh_size, sh_link) in enumerate(sections):
        name = read_cstr(shstr_off, shstr_size, sh_name, "shstrtab")
        if name == ".rodata":
            _check_slice(data_len, sh_offset, sh_size, ".rodata")
            rodata_idx = idx
            rodata_off = sh_offset
            rodata_size = sh_size
        if sh_type == SHT_SYMTAB:
            _check_slice(data_len, sh_offset, sh_size, ".symtab")
            symtab_sec = (sh_offset, sh_size, sh_link)
            symtab_idx = idx
        elif sh_type == SHT_SYMTAB_SHNDX:
            _check_slice(data_len, sh_offset, sh_size, ".symtab_shndx")
            shndx_by_link[sh_link] = (sh_offset, sh_size)

    if rodata_idx is None or rodata_off is None or rodata_size is None or symtab_sec is None:
        raise ValueError(f"{path} missing .rodata or .symtab")

    sym_off, sym_size, str_idx = symtab_sec
    if sym_size % 24 != 0:
        raise ValueError(f"{path}: .symtab size {sym_size} is not a multiple of 24")
    if str_idx >= shnum:
        raise ValueError(f"{path}: .symtab sh_link={str_idx} out of range (shnum={shnum})")
    _, _, str_off, str_size, _ = sections[str_idx]
    _check_slice(data_len, str_off, str_size, ".strtab")

    ext_shndx = shndx_by_link.get(symtab_idx)

    syms: dict[str, tuple[int, int]] = {}
    for sym_i, pos in enumerate(range(sym_off, sym_off + sym_size, 24)):
        st_name, _info, _other, st_shndx, st_value, st_size = struct.unpack_from(
            "<IBBHQQ", data, pos
        )
        resolved_shndx = st_shndx
        if st_shndx == SHN_XINDEX:
            if ext_shndx is None:
                raise ValueError(
                    f"{path}: symbol {sym_i} uses SHN_XINDEX without a matching "
                    f"SHT_SYMTAB_SHNDX section for .symtab (index {symtab_idx})"
                )
            if (sym_i + 1) * 4 > ext_shndx[1]:
                raise ValueError(
                    f"{path}: truncated SHT_SYMTAB_SHNDX section (size {ext_shndx[1]}) "
                    f"for symbol index {sym_i}"
                )
            resolved_shndx = struct.unpack_from("<I", data, ext_shndx[0] + sym_i * 4)[0]
        if resolved_shndx == rodata_idx and st_size > 0:
            name = read_cstr(str_off, str_size, st_name, ".strtab")
            syms[name] = (st_value, st_size)

    return data, rodata_off, rodata_size, syms


def is_obfuscated(syms: dict[str, tuple[int, int]]) -> bool:
    """True when no .rodata symbol keeps a bindata name and most look like `_nvNNNNNNrm`."""
    if not syms or any("_BINDATA_LABEL_" in name for name in syms):
        return False
    renamed = sum(1 for name in syms if OBFUSCATED_SYM.match(name))
    return renamed * 2 > len(syms)


def open_rm_sibling(path: Path) -> Path | None:
    """`.../kernel/nvidia/nv-kernel.o_binary` -> `.../kernel-open/nvidia/nv-kernel.o_binary`."""
    parts = path.resolve().parts
    if len(parts) >= 3 and parts[-3] == "kernel" and parts[-2] == "nvidia":
        candidate = Path(*parts[:-3], "kernel-open", "nvidia", parts[-1])
        if candidate.is_file():
            return candidate
    return None


# ---- NVIDIA .run (makeself) package, read as data ----


def parse_makeself_header(head: bytes) -> tuple[int, str | None]:
    """Return (payload line number for `tail -n +N`, expected MD5 or None) from a makeself header."""
    skip = None
    md5 = None
    for line in head.split(b"\n")[:64]:
        m = re.match(rb"^skip=(\d+)\s*$", line)
        if m and skip is None:
            skip = int(m.group(1))
        m = re.match(rb"^MD5=([0-9a-f]{32})\s*$", line)
        if m and md5 is None:
            md5 = m.group(1).decode()
    if skip is None or skip < 4:
        raise ValueError("not a makeself archive: no usable skip= line in the header")
    return skip, md5


def _offset_after_lines(fh, n_lines: int) -> int:
    """Byte offset just past the first `n_lines` newlines (i.e. where `tail -n +n_lines+1` starts)."""
    fh.seek(0)
    for _ in range(n_lines):
        if not fh.readline():
            raise ValueError("makeself header is truncated")
    return fh.tell()


def _zstd_stream(fh):
    try:
        from compression import zstd  # Python 3.14+
    except ImportError:
        proc = subprocess.Popen(["zstd", "-dc"], stdin=fh, stdout=subprocess.PIPE)
        return proc.stdout, proc
    return zstd.open(fh, "rb"), None


def read_run_members(run: Path, members: tuple[str, ...]) -> dict[str, bytes]:
    """Verify a makeself .run's MD5 and pull named members out of its zstd tar payload."""
    with open(run, "rb") as fh:
        skip, md5 = parse_makeself_header(fh.read(65536))
        if md5 is not None:
            h = hashlib.md5()
            fh.seek(_offset_after_lines(fh, 3))
            for chunk in iter(lambda: fh.read(1 << 20), b""):
                h.update(chunk)
            if h.hexdigest() != md5:
                raise ValueError(f"{run}: MD5 {h.hexdigest()} != header MD5 {md5}; corrupt download?")
        fh.seek(_offset_after_lines(fh, skip - 1))
        stream, proc = _zstd_stream(fh)
        wanted = set(members)
        found: dict[str, bytes] = {}
        with tarfile.open(fileobj=stream, mode="r|") as tar:
            for info in tar:
                name = info.name[2:] if info.name.startswith("./") else info.name
                if name in wanted and info.isfile():
                    found[name] = tar.extractfile(info).read()
                    if len(found) == len(wanted):
                        break
        stream.close()
        if proc is not None:
            proc.kill()
            proc.wait()
    missing = wanted - found.keys()
    if missing:
        raise KeyError(f"{run}: package has no {', '.join(sorted(missing))}")
    print(f"{run}: package MD5 {'verified' if md5 else 'absent (not checked)'}")
    return found


def read_bindata(
    data: bytes,
    rodata_off: int,
    rodata_size: int,
    syms: dict[str, tuple[int, int]],
    sym: str,
    compressed: bool | None = None,
    expected_len: int | None = None,
) -> bytes:
    if sym not in syms:
        if not any(name.startswith("kgspBinArchive") for name in syms):
            raise KeyError(
                f"missing symbol {sym}: input ELF has no kgspBinArchive* symbols "
                f"(the proprietary {CLOSED_RM_MEMBER} renames them; pass {OPEN_RM_MEMBER} "
                "from the .run or open-gpu-kernel-modules, or the package itself with --run)"
            )
        raise KeyError(f"missing symbol {sym}")
    voff, size = syms[sym]
    if voff + size > rodata_size:
        raise ValueError(f"{sym}: symbol range [{voff}, {voff + size}) exceeds .rodata size {rodata_size}")
    raw = data[rodata_off + voff : rodata_off + voff + size]
    if compressed is False:
        if expected_len is None or len(raw) == expected_len:
            return raw
        # 620.x declares every bindata array as NvU64[] (`NV_DECLARE_ALIGNED(NvU64, 8)`), so the
        # symbol is the data rounded up to 8 bytes; the generator zero-fills the tail.
        if len(raw) == align_up(expected_len, 8) and not any(raw[expected_len:]):
            return raw[:expected_len]
        raise ValueError(f"{sym}: {len(raw)} bytes, expected {expected_len} (or 8-byte padded)")
    if compressed is None and expected_len is not None and len(raw) == expected_len:
        return raw
    gzip = len(raw) >= 2 and raw[0] == 0x1F and raw[1] == 0x8B
    d = zlib.decompressobj(16 + zlib.MAX_WBITS if gzip else -zlib.MAX_WBITS)
    out = d.decompress(raw)
    if not d.eof:
        raise ValueError(f"{sym}: compressed stream is truncated")
    tail = d.unused_data
    if not gzip:
        # NVIDIA's bindata: raw deflate + the gzip trailer (CRC32, ISIZE), which is checked here.
        if len(tail) < 8 or struct.unpack_from("<II", tail, 0) != (
            zlib.crc32(out) & 0xFFFFFFFF,
            len(out) & 0xFFFFFFFF,
        ):
            raise ValueError(f"{sym}: missing or wrong CRC32/ISIZE trailer after the deflate stream")
        tail = tail[8:]
    # Only the 620.x NvU64 padding may follow (`NV_DECLARE_ALIGNED(NvU64, 8)` arrays, zero-filled).
    if len(tail) >= 8 or any(tail):
        raise ValueError(f"{sym}: {len(tail)} unexpected bytes after the compressed data")
    if expected_len is not None and len(out) != expected_len:
        raise ValueError(f"{sym}: decompressed len {len(out)} != expected {expected_len}")
    return out


def pack_riscv_bootloader(desc: bytes, image: bytes) -> bytes:
    header_off = 0x18
    data_off = header_off + len(desc)
    total_size = align_up(data_off + len(image), 0x100)
    bin_hdr = struct.pack("<6I", 0x10DE, 1, total_size, header_off, data_off, len(image))
    return bin_hdr + desc + image


def pack_hs_booter(
    sig_prod: bytes,
    patch_loc: bytes,
    patch_sig: bytes,
    patch_meta: bytes,
    num_sigs: bytes,
    header_prod: bytes,
    image_prod: bytes,
) -> bytes:
    header_off = 0x18
    hs_hdr_size = 9 * 4  # 0x24
    sig_prod_off = header_off + hs_hdr_size  # 0x3c
    patch_loc_off = sig_prod_off + len(sig_prod)
    patch_sig_off = patch_loc_off + len(patch_loc)
    meta_off = patch_sig_off + len(patch_sig)
    num_sigs_off = meta_off + len(patch_meta)
    load_hdr_off = num_sigs_off + len(num_sigs)
    data_off = load_hdr_off + len(header_prod)
    total_size = align_up(data_off + len(image_prod), 0x100)

    bin_hdr = struct.pack("<6I", 0x10DE, 1, total_size, header_off, data_off, len(image_prod))
    hs_hdr = struct.pack(
        "<9I",
        sig_prod_off,
        len(sig_prod),
        patch_loc_off,
        patch_sig_off,
        meta_off,
        len(patch_meta),
        num_sigs_off,
        load_hdr_off,
        len(header_prod),
    )
    return (
        bin_hdr
        + hs_hdr
        + sig_prod
        + patch_loc
        + patch_sig
        + patch_meta
        + num_sigs
        + header_prod
        + image_prod
    )


def extract_hs_archive(
    data: bytes, rodata_off: int, rodata_size: int, syms: dict[str, tuple[int, int]], prefix: str
) -> bytes:
    num_sigs = read_bindata(
        data, rodata_off, rodata_size, syms, f"{prefix}_BINDATA_LABEL_NUM_SIGS_data", False, expected_len=4
    )
    count = struct.unpack_from("<I", num_sigs, 0)[0]
    if count == 0 or count > MAX_HS_SIG_COUNT:
        raise ValueError(f"{prefix}: invalid HS signature count {count}")
    sig_prod = read_bindata(
        data,
        rodata_off,
        rodata_size,
        syms,
        f"{prefix}_BINDATA_LABEL_SIG_PROD_data",
        False,
        expected_len=count * 384,
    )
    patch_loc = read_bindata(
        data, rodata_off, rodata_size, syms, f"{prefix}_BINDATA_LABEL_PATCH_LOC_data", False, expected_len=4
    )
    patch_sig = read_bindata(
        data, rodata_off, rodata_size, syms, f"{prefix}_BINDATA_LABEL_PATCH_SIG_data", False, expected_len=4
    )
    patch_meta = read_bindata(
        data, rodata_off, rodata_size, syms, f"{prefix}_BINDATA_LABEL_PATCH_META_data", False, expected_len=12
    )
    header_prod = read_bindata(
        data, rodata_off, rodata_size, syms, f"{prefix}_BINDATA_LABEL_HEADER_PROD_data", True, expected_len=36
    )
    image_prod = read_bindata(
        data, rodata_off, rodata_size, syms, f"{prefix}_BINDATA_LABEL_IMAGE_PROD_data", True
    )
    return pack_hs_booter(sig_prod, patch_loc, patch_sig, patch_meta, num_sigs, header_prod, image_prod)


CHIPS = {
    "ga102": {
        "bootloader": "kgspBinArchiveGspRmBoot_GA102",
        "booter_load": "kgspBinArchiveBooterLoadUcode_GA102",
        "booter_unload": "kgspBinArchiveBooterUnloadUcode_GA102",
    },
    "ad102": {
        "bootloader": "kgspBinArchiveGspRmBoot_AD102",
        "booter_load": "kgspBinArchiveBooterLoadUcode_AD102",
        "booter_unload": "kgspBinArchiveBooterUnloadUcode_AD102",
        "scrubber": "ksec2BinArchiveSecurescrubUcode_AD10X",
    },
}


def build_chip(rm: RmObject, chip: str, suffix: str) -> dict[str, bytes]:
    """Pack the linux-firmware style files for one chip from a parsed, symbol-bearing RM object."""
    data, rodata_off, rodata_size, syms = rm
    spec = CHIPS[chip]
    bl_prefix = spec["bootloader"]
    desc = read_bindata(
        data, rodata_off, rodata_size, syms, f"{bl_prefix}_BINDATA_LABEL_UCODE_DESC_PROD_data", True
    )
    img = read_bindata(
        data, rodata_off, rodata_size, syms, f"{bl_prefix}_BINDATA_LABEL_UCODE_IMAGE_PROD_data", True
    )
    outputs = {
        f"bootloader-{suffix}.bin": pack_riscv_bootloader(desc, img),
        f"booter_load-{suffix}.bin": extract_hs_archive(data, rodata_off, rodata_size, syms, spec["booter_load"]),
        f"booter_unload-{suffix}.bin": extract_hs_archive(
            data, rodata_off, rodata_size, syms, spec["booter_unload"]
        ),
    }
    if "scrubber" in spec:
        outputs[f"scrubber-{suffix}.bin"] = extract_hs_archive(data, rodata_off, rodata_size, syms, spec["scrubber"])
    return outputs


def cross_check_closed(rm: RmObject, chip: str, closed: bytes) -> int:
    """Every PROD bindata blob of >= 16 bytes must occur byte-for-byte in the proprietary object.

    Shorter blobs (sig counts, patch locations) are too small to locate unambiguously.
    Returns the number of blobs checked; raises on the first one that is absent.
    """
    data, rodata_off, _rodata_size, syms = rm
    prefixes = tuple(CHIPS[chip].values())
    checked = 0
    for name in sorted(syms):
        if not name.startswith(prefixes) or "_PROD_data" not in name:
            continue
        voff, size = syms[name]
        if size < 16:
            continue
        raw = data[rodata_off + voff : rodata_off + voff + size]
        if closed.find(raw) < 0:
            raise ValueError(f"{name} ({size} bytes) is not present in the proprietary RM object")
        checked += 1
    return checked


def load_symbolic_rm(path: Path, data: bytes | None = None) -> RmObject:
    """Parse an RM object; on the renamed proprietary object fall back to its kernel-open sibling."""
    rm = parse_elf64_rodata_and_syms(path, data)
    if not is_obfuscated(rm[3]):
        return rm
    sibling = open_rm_sibling(path) if data is None else None
    if sibling is not None:
        print(f"{path}: symbols are renamed (_nvNNNNNNrm); using {sibling}")
        return parse_elf64_rodata_and_syms(sibling)
    raise ObfuscatedObjectError(
        f"{path} is the proprietary RM object, whose symbols are renamed (_nvNNNNNNrm), so the "
        f"bindata blobs cannot be found by name. Pass the open RM object "
        f"({OPEN_RM_MEMBER} in the same NVIDIA package) with --rm-object, or the package itself "
        f"with --run NVIDIA-Linux-x86_64-<ver>.run"
    )


def _write_file_atomic(dst: Path, blob: bytes) -> None:
    fd, tmp_name = tempfile.mkstemp(prefix=f".{dst.name}.", suffix=".tmp", dir=dst.parent)
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "wb") as fh:
            fh.write(blob)
            fh.flush()
        os.chmod(tmp_path, 0o644)
        os.replace(tmp_path, dst)
    except BaseException:
        try:
            tmp_path.unlink(missing_ok=True)
        except OSError:
            pass
        raise


def write_outputs(out_dir: Path, chip: str, outputs: dict[str, bytes]) -> None:
    gsp_dir = out_dir / chip / "gsp"
    gsp_dir.mkdir(parents=True, exist_ok=True)
    for fname, blob in outputs.items():
        dst = gsp_dir / fname
        _write_file_atomic(dst, blob)
        digest = hashlib.sha256(blob).hexdigest()[:16]
        print(f"{dst}: {len(blob)} bytes sha256={digest}...")


def extract_chip_from_parsed(
    data: bytes,
    rodata_off: int,
    rodata_size: int,
    syms: dict[str, tuple[int, int]],
    chip: str,
    out_dir: Path,
    suffix: str,
) -> None:
    write_outputs(out_dir, chip, build_chip((data, rodata_off, rodata_size, syms), chip, suffix))


def extract_chip(rm_object: Path, chip: str, out_dir: Path, suffix: str) -> None:
    write_outputs(out_dir, chip, build_chip(load_symbolic_rm(rm_object), chip, suffix))


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    src = ap.add_mutually_exclusive_group()
    src.add_argument(
        "--run",
        type=Path,
        help="NVIDIA-Linux-x86_64-<ver>.run package; read as data (MD5-checked, never executed)",
    )
    src.add_argument(
        "--rm-object",
        type=Path,
        default=Path("/usr/src/nvidia-580.178.04/nvidia/nv-kernel.o_binary"),
        help="Path to a 580.x nv-kernel.o_binary; the open (kernel-open) object keeps the "
        "bindata symbol names, the proprietary one does not",
    )
    ap.add_argument(
        "--closed-object",
        type=Path,
        help="Proprietary nv-kernel.o_binary to cross-check the blobs against (automatic with --run)",
    )
    ap.add_argument(
        "--chip",
        choices=[*CHIPS.keys(), "all"],
        default="ad102",
        help="Target chip family (default: ad102)",
    )
    ap.add_argument(
        "--out-dir",
        type=Path,
        default=Path("/lib/firmware/nvidia"),
        help="Firmware root directory (default: /lib/firmware/nvidia)",
    )
    ap.add_argument("--suffix", default="580", help="Filename version suffix (default: 580)")
    args = ap.parse_args(argv)

    chips = list(CHIPS.keys()) if args.chip == "all" else [args.chip]
    try:
        closed: bytes | None = None
        if args.run is not None:
            members = read_run_members(args.run, (OPEN_RM_MEMBER, CLOSED_RM_MEMBER))
            rm = load_symbolic_rm(args.run / OPEN_RM_MEMBER, members[OPEN_RM_MEMBER])
            closed = members[CLOSED_RM_MEMBER]
        else:
            rm = load_symbolic_rm(args.rm_object)
            if args.closed_object is not None:
                closed = args.closed_object.read_bytes()
        built = {chip: build_chip(rm, chip, args.suffix) for chip in chips}
        if closed is not None:
            for chip in chips:
                try:
                    n = cross_check_closed(rm, chip, closed)
                except ValueError as e:
                    raise ValueError(f"{e}; nothing written") from e
                print(f"{chip}: {n} image/signature blobs found byte-identical in the proprietary RM object")
        for chip in chips:
            write_outputs(args.out_dir, chip, built[chip])
    except (OSError, ValueError, KeyError, zlib.error) as exc:
        msg = exc.args[0] if isinstance(exc, KeyError) and exc.args else str(exc)
        print(f"error: {msg}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
