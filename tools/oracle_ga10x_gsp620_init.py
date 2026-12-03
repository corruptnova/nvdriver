#!/usr/bin/env python3
"""GSP_INIT system-info vectors, recorded by running NVIDIA's own encoder (open-gpu-kernel-modules 620.73.04).

GSP-RM 620 boots with `GMCAPI_CMD_GSP_INIT`, whose request is the NVKV stream `_kgspEncodeSystemInfo` builds
(src/kernel/gpu/gsp/kernel_gsp.c), registry keys included (`_kgspEncodePackedRegistryKeys`). This tool compiles
both functions verbatim, with the real NVKV, GMCAPI, ACPI, rmconfig and version headers, against stand-ins for
the RM objects they read (`tools/oracle_ga10x_gsp620_init.c`), runs them over fixed and pseudo-random scenarios
(GPU state, ACPI data, packed registry tables, buffer limits) and writes the scenarios and NVIDIA's output to
`src/nvidia/src/gpu/ga10x_gsp620_init_vectors.rs`. `ga10x_gsp620_init_tests.rs` replays them on the Rust encoder.

The scenario fields are listed once (FIELDS) and emitted to both the C table and the Rust vectors.

Usage:
  python3 tools/oracle_ga10x_gsp620_init.py [--root target/ref-ogkm/620.73.04] [--check]
"""
import argparse
import os
import random
import re
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_REF = ROOT / "target/ref-ogkm/620.73.04"
OUT = ROOT / "src/nvidia/src/gpu/ga10x_gsp620_init_vectors.rs"
EXPECTED_TAG = "620.73.04"
FILL = 0xA5A5A5A5A5A5A5A5
REG_BYTES = 8192
MAX_WORDS = 8192

INCLUDE_DIRS = (
    "src/common/sdk/nvidia/inc",
    "src/common/inc",
    "src/nvidia/inc",
    "src/nvidia/inc/kernel",
    "src/nvidia/inc/libraries",
    "src/nvidia/arch/nvalloc/common/inc",
    "src/nvidia/interface",
    "src/nvidia/generated",
    "src/common/inc/swref",
)

# (name, array length or 0 for a scalar). Every value is a u64 in both languages.
FIELDS = [
    ("dev", 0), ("subdev", 0), ("rev", 0), ("phys", 4), ("dbdf", 0), ("oor_arch", 0),
    ("has_bif", 0), ("mirror_ok", 0), ("mirror_base", 0), ("mirror_size", 0), ("mnoc", 0), ("flr", 0),
    ("ppc_present", 0), ("ppc_value", 0), ("bar0_64b", 0), ("l1ss", 0), ("devctl2", 0), ("linkcap", 0),
    ("atomics_op", 0), ("atomics_cpl", 0),
    ("sim", 0), ("sim_addr", 0), ("has_notify", 0), ("notify_addr", 0), ("console", 0), ("max_user_va", 0),
    ("has_cl", 0), ("cl_props", 0), ("chipset_id", 0), ("fhb", 5), ("cs", 5), ("page_size", 0),
    ("acpi_valid", 0), ("dod_status", 0), ("dod_len_bytes", 0), ("dod_ids", 16), ("jt_status", 0),
    ("jt_caps", 0), ("jt_rev", 0), ("jt_sbios", 0), ("mux_len", 0), ("mux", 144), ("caps_status", 0),
    ("optimus_caps", 0),
    ("hyp_type", 0), ("vcfg", 0), ("vf_total", 0), ("vf_off", 0), ("vf_bar", 3), ("vf64", 3), ("timer_off", 0),
    ("grid_csp", 0),
    ("behind_bridge", 0), ("l0s_unsup", 0), ("l1_unsup", 0), ("l1_por", 0), ("l1_por_mobile", 0), ("cxl", 0),
    ("upstream_valid", 0),
    ("has_mux", 0), ("passthru", 0), ("primary", 0), ("s0ix", 0), ("dyn_gran", 0), ("grid_supported", 0),
    ("reserve_zero", 0),
    ("hdmi_frl", 0), ("preserve", 0), ("tdisp", 0), ("tdr", 0), ("has_disp", 0), ("stretch_vblank", 0),
    ("window_mapped", 0), ("has_fsp", 0), ("clock_boost", 0),
    ("limit", 0),
]

DWORD, BINARY, STRING = 1, 2, 3


def registry(entries) -> bytes:
    """A PACKED_REGISTRY_TABLE as osPackageRegistry lays it out: size, numEntries, 16-byte entries (nameOffset,
    type, data, length), then names and data. entries: (name, type, value[, length override])."""
    n = len(entries)
    head = 8 + 16 * n
    blob = bytearray()
    ents = []
    for e in entries:
        name, ty, val = e[0], e[1], e[2]
        name_off = head + len(blob)
        blob += name + b"\0"
        if ty in (BINARY, STRING):
            data, length = head + len(blob), len(val)
            blob += val
        else:
            data, length = val, 4
        if len(e) > 3:
            length = e[3]
        ents.append((name_off, ty, data, length))
    out = bytearray(struct.pack("<II", head + len(blob), n))
    for name_off, ty, data, length in ents:
        out += struct.pack("<IB3xII", name_off, ty, data, length)
    out += blob
    assert len(out) <= REG_BYTES
    return bytes(out)


STOCK_REGISTRY = [(b"RMSecBusResetEnable", DWORD, 1), (b"RMForcePcieConfigSave", DWORD, 1),
                  (b"RMDevidCheckIgnore", DWORD, 1)]


def base() -> dict:
    s = {name: ([0] * n if n else 0) for name, n in FIELDS}
    s["limit"] = 8192
    return s


def laptop() -> dict:
    """An AD107 laptop with Optimus ACPI data, as the 580 path fills GspSystemInfo today."""
    s = base()
    s.update(dev=0x28A010DE, subdev=0x0B2A1028, rev=0xA1, phys=[0xB2000000, 0x4000000000, 0x4200000000, 0x3000],
             dbdf=0x0100, oor_arch=0, has_bif=1, mirror_ok=1, mirror_base=0x88000, mirror_size=0x1000, flr=1,
             bar0_64b=1, linkcap=0x0047AC44, console=0, max_user_va=0x7FFFFFFFF000, has_cl=1, cl_props=1,
             page_size=4096, acpi_valid=1, dod_status=0, dod_len_bytes=12, jt_status=0, jt_caps=0x1A1F,
             jt_rev=0x200, jt_sbios=1, caps_status=0, optimus_caps=0x1F001, behind_bridge=1, primary=0)
    s["dod_ids"][:3] = [0x80000100, 0x80008320, 0x80000301]
    s["reg"] = registry(STOCK_REGISTRY)
    return s


def rnd_scenario(r: random.Random) -> dict:
    s = base()
    b = lambda: r.randrange(2)
    u32 = lambda: r.choice([0, r.getrandbits(8), r.getrandbits(32)])
    u64 = lambda: r.choice([0, r.getrandbits(32), r.getrandbits(64)])
    for name, n in FIELDS:
        if name == "limit":
            continue
        if n:
            s[name] = [u64() for _ in range(n)]
        else:
            s[name] = u64()
    for name in ("has_bif", "mirror_ok", "mnoc", "flr", "ppc_present", "bar0_64b", "sim", "has_notify",
                 "has_cl", "acpi_valid", "jt_sbios", "behind_bridge", "l0s_unsup", "l1_unsup", "l1_por",
                 "l1_por_mobile", "cxl", "upstream_valid", "has_mux", "passthru", "primary", "s0ix", "dyn_gran",
                 "grid_supported", "reserve_zero", "hdmi_frl", "preserve", "tdisp", "tdr", "has_disp",
                 "stretch_vblank", "window_mapped", "has_fsp", "clock_boost"):
        s[name] = b()
    s["vf64"] = [b(), b(), b()]
    s["dev"], s["subdev"], s["rev"] = u32(), u32(), u32()
    s["oor_arch"] = r.randrange(7)
    s["fhb"] = [r.getrandbits(16) for _ in range(4)] + [r.getrandbits(8)]
    s["cs"] = [r.getrandbits(16) for _ in range(4)] + [r.getrandbits(8)]
    for name in ("mirror_base", "mirror_size", "ppc_value", "l1ss", "devctl2", "linkcap", "atomics_cpl",
                 "chipset_id", "dod_status", "jt_status", "jt_caps", "caps_status", "optimus_caps", "hyp_type",
                 "vf_total", "vf_off", "grid_csp"):
        s[name] = u32()
    s["jt_rev"] = r.getrandbits(16)
    s["vcfg"] = r.getrandbits(16)
    s["dod_len_bytes"] = r.randrange(65)
    s["dod_ids"] = [u32() for _ in range(16)]
    s["mux_len"] = r.choice([0, 0, 1, 2, 3, r.randrange(17)])
    s["mux"] = [u32() for _ in range(144)]
    ents = []
    for i in range(r.randrange(6)):
        ty = r.choice([DWORD, DWORD, BINARY, STRING])
        name = bytes(r.randrange(0x41, 0x5B) for _ in range(r.randrange(1, 40)))
        if ty == DWORD:
            ents.append((name, ty, u32()))
        elif ty == BINARY:
            ents.append((name, ty, bytes(r.getrandbits(8) for _ in range(r.randrange(0, 30)))))
        else:
            ents.append((name, ty, bytes(r.randrange(0x20, 0x7F) for _ in range(r.randrange(0, 20))) + b"\0"))
    s["reg"] = registry(ents)
    return s


def scenarios() -> list[dict]:
    out = []
    s = laptop()
    out.append(s)
    s = base()  # nothing optional present, empty registry
    s["reg"] = registry([])
    out.append(s)
    s = laptop()  # every registry type, a skipped empty entry, a skipped >4096 binary, MUX rows
    s["mux_len"] = 2
    s["mux"] = list(range(1, 145))
    s["reg"] = registry(STOCK_REGISTRY + [
        (b"RmBinaryKey", BINARY, bytes(range(10))), (b"RmStringKey", STRING, b"abc\0"),
        (b"RmEmpty", DWORD, 7, 0), (b"RmBig", BINARY, bytes(5000)), (b"RmStringNoNul", STRING, b"xyz"),
        (b"RmStringShort", STRING, b"hello\0world", 3), (b"RmBinEmpty", BINARY, b"")])
    out.append(s)
    for name_len in (255, 256):  # regKeyNameLength = strlen + 1: 256 passes, 257 is refused
        s = laptop()
        s["reg"] = registry([(b"A" * name_len, DWORD, 5)])
        out.append(s)
    s = laptop()  # unknown entry type: NV_ERR_INVALID_STATE after the good entries
    s["reg"] = registry(STOCK_REGISTRY[:2] + [(b"RmBad", 7, 1)] + STOCK_REGISTRY[2:])
    out.append(s)
    s = laptop()  # sim and notify surfaces, display and FSP present, every flag set, other arch
    s.update(sim=1, sim_addr=0x123456000, has_notify=1, notify_addr=0x7654321000, has_disp=1, stretch_vblank=1,
             window_mapped=1, has_fsp=1, clock_boost=1, oor_arch=3, mirror_ok=0)
    for f in ("mnoc", "ppc_present", "l0s_unsup", "l1_unsup", "l1_por", "l1_por_mobile", "cxl", "upstream_valid",
              "has_mux", "passthru", "primary", "s0ix", "dyn_gran", "grid_supported", "reserve_zero", "hdmi_frl",
              "preserve", "tdisp", "tdr"):
        s[f] = 1
    s["vf64"] = [1, 1, 1]
    out.append(s)
    full = laptop()
    for limit in (0, 1, 5, 40, 79, 80, 81):  # BUFFER_TOO_SMALL with partial writes, and the exact fit
        s = dict(full, limit=limit)
        out.append(s)
    r = random.Random(0x620_7304)
    for _ in range(60):
        s = rnd_scenario(r)
        if r.randrange(5) == 0:
            s["limit"] = r.randrange(120)
        out.append(s)
    return out


def c_table(scns) -> str:
    lines = ["typedef struct Scn {"]
    for name, n in FIELDS:
        lines.append(f"    NvU64 {name}{f'[{n}]' if n else ''};")
    lines += [f"    unsigned char reg[{REG_BYTES}];", "} Scn;", "static const Scn SCN[] = {"]
    for s in scns:
        parts = []
        for name, n in FIELDS:
            v = s[name]
            parts.append(f".{name} = " + ("{" + ", ".join(f"{x:#x}ULL" for x in v) + "}" if n else f"{v:#x}ULL"))
        parts.append(".reg = {" + ", ".join(str(x) for x in s["reg"]) + "}")
        lines.append("    { " + ", ".join(parts) + " },")
    lines += ["};", f"#define N_SCN {len(scns)}u", ""]
    return "\n".join(lines)


def excerpt(text: str, start: str, end: str) -> str:
    i = text.index(start)
    j = text.index(end, i) + len(end)
    return text[i:j]


def macros(text: str, prefix: str) -> str:
    out, take = [], False
    for line in text.splitlines():
        if line.startswith(prefix):
            take = True
        if take:
            out.append(line)
            take = line.rstrip().endswith("\\")
    return "\n".join(out)


def excerpts(ref: Path) -> tuple[str, str]:
    gen = ref / "src/nvidia/generated"
    gpu = (gen / "g_gpu_nvoc.h").read_text()
    chipset = (gen / "g_chipset_nvoc.h").read_text()
    osh = (gen / "g_os_nvoc.h").read_text()
    sc = (ref / "src/nvidia/inc/kernel/gpu/gsp/gsp_static_config.h").read_text()
    kg = (ref / "src/nvidia/src/kernel/gpu/gsp/kernel_gsp.c").read_text()
    types = "\n".join([
        "/* g_gpu_nvoc.h, verbatim */",
        macros(gpu, "#define OOR_ARCH_DEF("),
        "NV_ENUM_DEF(OOR_ARCH, OOR_ARCH_DEF)",
        macros(gpu, "#define NV_GPU_DEFAULT_TIMEOUT_US_"),
        "/* g_chipset_nvoc.h, verbatim */",
        "typedef struct\n{\n" + excerpt(chipset, "    NvU16               deviceID;", "} BUSINFO;"),
        "/* g_os_nvoc.h, verbatim */",
        excerpt(osh, "typedef struct PACKED_REGISTRY_ENTRY", "} PACKED_REGISTRY_TABLE;"),
        macros(osh, "#define REGISTRY_TABLE_ENTRY_TYPE_"),
        "/* gsp_static_config.h, verbatim */",
        excerpt(sc, "static inline NvU32 gmcapiOorArchRmToGmcapi(", "\n}\n"),
    ])
    funcs = "\n".join([
        "/* kernel_gsp.c, verbatim */",
        excerpt(kg, "static NV_STATUS\n_kgspEncodePackedRegistryKeys(",
                "    #undef NVKV_PREFIX\n\n    return nvStatus;\n}\n"),
        excerpt(kg, "static NV_STATUS\n_kgspEncodeSystemInfo\n(", "    #undef NVKV_PREFIX\n\n    return NV_OK;\n}\n"),
    ])
    return types + "\n", funcs


SHIM_NVPORT = """#pragma once
#include <string.h>
#define portMemSet(p, v, n) memset((p), (v), (n))
#define portMemCopy(d, dn, s, sn) memcpy((d), (s), (sn))
#define portStringLength(s) strlen(s)
static inline NvLength portStringLengthSafe(const char *str, NvLength maxLength)
{
    const char *begin = str;
    while ((0 != maxLength--) && ('\\0' != *str))
        str++;
    return str - begin;
}
"""
SHIM_ASSERT = """#pragma once
#define NV_ASSERT(x) ((void)0)
#define NV_ASSERT_OR_RETURN(cond, ret) do { if (!(cond)) return (ret); } while (0)
#define NV_ASSERT_OK_OR_RETURN(expr) do { NV_STATUS s__ = (expr); if (s__ != NV_OK) return s__; } while (0)
"""
SHIM_PRINTF = "#pragma once\n#define NV_PRINTF(level, ...) ((void)0)\n"


def run(ref: Path, scns) -> list[tuple[int, int, list[int]]]:
    types, funcs = excerpts(ref)
    with tempfile.TemporaryDirectory() as tmp:
        t = Path(tmp)
        (t / "nvport").mkdir()
        (t / "utils").mkdir()
        (t / "nvport/nvport.h").write_text(SHIM_NVPORT)
        (t / "utils/nvassert.h").write_text(SHIM_ASSERT)
        (t / "utils/nvprintf.h").write_text(SHIM_PRINTF)
        (t / "kgsp_excerpt.h").write_text(types)
        (t / "kgsp_functions.h").write_text(funcs)
        (t / "scenarios.h").write_text(c_table(scns))
        exe = t / "sysinfo"
        cmd = ["cc", "-std=gnu11", "-O1", "-w", "-DNVCPU_X86_64=1", "-DNV_UNIX=1", "-DNV_LINUX=1", "-I", str(t)]
        for d in INCLUDE_DIRS:
            cmd += ["-I", str(ref / d)]
        cmd += ["-o", str(exe), str(ROOT / "tools/oracle_ga10x_gsp620_init.c")]
        subprocess.run(cmd, check=True)
        out = subprocess.run([str(exe)], check=True, capture_output=True, text=True).stdout
    res = []
    for line in out.splitlines():
        k, st, cnt, n, *w = line.split()
        words = [int(x) for x in w[:int(n)]]
        while words and words[-1] == FILL:
            words.pop()
        res.append((int(st), int(cnt), words))
    return res


def hexes(xs) -> str:
    return ", ".join(f"{x:#x}" for x in xs)


def render(scns, res, tag: str) -> str:
    r = [
        "// Generated by tools/oracle_ga10x_gsp620_init.py; do not edit.",
        f"//! GSP_INIT system info: scenarios and what NVIDIA's `_kgspEncodeSystemInfo` (open-gpu-kernel-modules {tag},",
        "//! compiled verbatim against stand-in RM state) encoded for each. `ga10x_gsp620_init_tests.rs` replays them.",
        "",
        f"pub const FILL: u64 = {FILL:#x};",
        f"pub const MAX_WORDS: usize = {MAX_WORDS};",
        "",
        "/// One scenario: the RM state the encoder reads (see tools/oracle_ga10x_gsp620_init.c for how each field",
        "/// is used), the packed registry table, the kvLimit, and NVIDIA's status, *pOutCount and buffer (up to its",
        "/// last word that is not FILL).",
        "pub struct Scn {",
    ]
    for name, n in FIELDS:
        r.append(f"    pub {name}: {f'[u64; {n}]' if n else 'u64'},")
    r += ["    pub reg: &'static [u8],", "    pub status: u32,", "    pub count: u32,", "    pub out: &'static [u64],",
          "}", "", "#[rustfmt::skip]", "pub const SCN: &[Scn] = &["]
    for s, (st, cnt, words) in zip(scns, res):
        r.append("    Scn {")
        for name, n in FIELDS:
            v = s[name]
            r.append(f"        {name}: " + (f"[{hexes(v)}]," if n else f"{v:#x},"))
        reg = s["reg"][:struct.unpack_from("<I", s["reg"])[0]] if s["reg"] else b""
        r.append(f"        reg: &[{', '.join(str(x) for x in reg)}],")
        r.append(f"        status: {st:#x}, count: {cnt},")
        r.append(f"        out: &[{hexes(words)}],")
        r.append("    },")
    r.append("];")
    return "\n".join(r) + "\n"


# ---- static info (the GSP_INIT response) ----

STATIC_FIELDS = [
    ("gid", 256), ("board_id", 1), ("chip_sku", 9), ("chip_sku_mod", 5), ("sku_config_version", 1),
    ("project", 5), ("project_sku", 5), ("cdp", 6), ("project_sku_mod", 2), ("business_cycle", 1),
    ("num_fb_regions", 1), ("fb_region", 16 * 8), ("pdi_valid", 1), ("pdi", 1), ("sriov_bar_size", 3),
    ("sriov_max_gfid", 1), ("engine_caps", 3), ("poison_fuse_enabled", 1), ("fb_length", 1), ("gpu_name", 64),
    ("gpu_short_name", 64), ("branding", 9), ("power", 4), ("mig_supported", 1), ("rtd3_gc6_total_board_power", 1),
    ("rtd3_gc6_perst_delay", 1), ("bar1_pde_base", 1), ("bar2_pde_base", 1), ("vbios_valid", 1), ("vbios", 4),
    ("page_retirement_supported", 1), ("split_vas", 1), ("cl_rootport_needs_nosnoop_war", 1),
    ("internal_handles", 3), ("self_hosted", 1), ("ats_supported", 1), ("sys_l2_cache_coherent", 1),
    ("gpu_uefi", 1), ("efi_init", 1), ("ecid", 2), ("non_wpr_heap_offset", 1), ("frts_offset", 1),
    ("bus_reset_required", 1), ("chip_sub_rev", 1), ("emulation_rev1", 1), ("vmmu_segment_size", 1),
    ("vgx_version_set", 1), ("vgx_version", 1),
]


def kv_ins(op, idx, key, count):
    return ((count & 0xFFFFFFFF) << 32) | ((op & 0xF) << 28) | ((idx & 0xFFF) << 16) | (key & 0xFFFF)


def kv_imm32(idx, key, v):
    return [kv_ins(0, idx, key, v)]


def kv_seq32(idx, key, vals):
    words = [kv_ins(1, idx, key, len(vals))]
    vals = list(vals) + [0] * (len(vals) % 2)
    words += [vals[i] | vals[i + 1] << 32 for i in range(0, len(vals), 2)]
    return words


def kv_seq64(idx, key, vals):
    return [kv_ins(2, idx, key, len(vals))] + list(vals)


def kv_bytes(op, idx, key, data, count=None):
    data = bytes(data)
    pad = data + bytes(-len(data) % 8)
    return [kv_ins(op, idx, key, len(data) if count is None else count)] + \
        [int.from_bytes(pad[i:i + 8], "little") for i in range(0, len(pad), 8)]


def kv_arr8(idx, key, data):
    return kv_bytes(3, idx, key, data)


def kv_arr32(idx, key, vals):
    return kv_bytes(4, idx, key, b"".join(v.to_bytes(4, "little") for v in vals), len(vals))


def kv_arr64(idx, key, vals):
    return [kv_ins(5, idx, key, len(vals))] + list(vals)


# NVGMC_SC_* from the headers (filled by sc_defs): keys, and the single-bit fields of the flag-word keys.
SC: dict[str, int] = {}
SC_BITS: dict[str, tuple[int, int]] = {}


def sc_defs(ref: Path) -> None:
    for h in ("gmcapi_gsp_config.h", "gmcapi_gsp_config_unstable.h"):
        t = (ref / "src/nvidia/interface/gmcapi" / h).read_text()
        for name, val in re.findall(r"^#define NVGMC_SC_(\w+)\s+(0x[0-9a-fA-F]+)\b", t, re.M):
            SC[name] = int(val, 16)
        for name, hi, lo in re.findall(r"^#define NVGMC_SC_(\w+)\s+(\d+):(\d+)", t, re.M):
            SC_BITS[name] = (int(hi), int(lo))


def laptop_static() -> list[int]:
    """What GSP-RM could plausibly return for an AD107 laptop (values made up; the keys and shapes are real)."""
    w = []
    w += kv_arr8(0, SC["GPU_NAME_STRING"], b"NVIDIA GeForce RTX 4060 Laptop GPU\0")
    w += kv_arr8(0, SC["GPU_SHORT_NAME_STRING"], b"AD107\0")
    w += kv_arr8(0, SC["GPU_GID_SHA1"], bytes(range(0x40, 0x50)))
    w += kv_seq32(0, SC["SKU_BOARD_ID"], [0x1234, 1, 7])
    w += kv_imm32(0, SC["CHIP_SUB_REV"], 0xA1)
    w += kv_arr8(0, SC["CHIP_SKU"], b"0x28A0\0")
    w += kv_arr8(0, SC["PROJECT"], b"3612\0")
    w += kv_seq32(0, SC["INTERNAL_CLIENT_HANDLE"], [0xC1D00002, 0x5C000001, 0x5C000002])
    w += kv_imm32(0, SC["FB_REGION_COUNT"], 3)
    for i, (base, limit, resv, perf, tag, flags) in enumerate([
            (0, 0x1FFFFFFF, 0, 0x3ff, 0, 7), (0x20000000, 0x1F5FFFFFF, 0x2000000, 0x3ff, 3, 3),
            (0x1F6000000, 0x1FFFFFFFF, 0, 0, 1, 4)]):
        w += kv_seq64(i, SC["FB_REGION_BASE"], [base, limit, resv])
        w += kv_seq32(i, SC["FB_REGION_PERFORMANCE"], [perf, flags, tag])
    w += kv_seq32(0, SC["GC6_RTD3_TOTAL_BOARD_POWER"], [0x12345, 0x80])
    w += kv_seq64(0, SC["FB_LENGTH"], [0x200000000])
    w += kv_seq64(0, SC["BAR1_PDE_BASE"], [0x1FF800000, 0x1FF900000])
    w += kv_arr64(0, SC["ECID_INFO"], [0x1122334455667788, 0x99AABBCC])
    w += kv_seq64(0, SC["VMMU_SEGMENT_SIZE"], [0x2000000])
    w += kv_seq64(0, SC["PDI"], [0xDEADBEEFCAFE])
    w += kv_seq32(0, SC["VBIOS_SUB_VENDOR"], [0x1028, 0x0B2A, 0x95071900, 0x01])
    w += kv_seq64(0, SC["WPR_LAYOUT_NON_WPR_HEAP_OFFSET"], [0x1FFE00000, 0x1FFF00000])
    w += kv_seq64(0, SC["BRANDING"], [1 << 6, 1 << 7 | 1 << 6 | 1 << 2, 0b0101])
    # GR0; COPY0-4; NVDEC0; NVENC0-1; SEC2; NVJPEG0; OFA0 (from engine type 1)
    w += kv_arr64(1, SC["ENGINE_MASK"], [1, 0x1F, 1, 3, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 1])
    w += kv_imm32(0, SC["VGX_VERSION"], 0x2A0000)
    w += kv_imm32(0, 0x0777, 5)  # an unknown key: ignored
    w += kv_seq64(0, SC["SRIOV_BAR0_SIZE"], [1, 2, 3])
    w += kv_imm32(0, SC["SRIOV_MAX_GFID"], 0)
    return w


def static_streams() -> list[list[int]]:
    base = laptop_static()
    out = [base, []]
    bad = [
        kv_seq64(0, SC["FB_REGION_BASE"], [1]),                     # index 0 >= numFBRegions 0
        kv_imm32(0, SC["FB_REGION_COUNT"], 17),                     # above the 16 maximum
        kv_imm32(0, SC["FB_REGION_COUNT"], 16) + kv_seq64(15, SC["FB_REGION_LIMIT"], [9]),  # the last index: fine
        kv_seq64(0, SC["SKU_BOARD_ID"], [1]),                       # U32 key sent as U64
        kv_imm32(1, SC["SKU_BOARD_ID"], 1),                         # single-value key with index 1
        kv_arr8(0, SC["GPU_NAME_STRING"], b""),                     # string of count 0
        kv_arr8(0, SC["CHIP_SKU"], b"123456789"),                   # 9 bytes: fits chipSKU[9]
        kv_arr8(0, SC["CHIP_SKU"], b"1234567890"),                  # 10 bytes: too long
        kv_arr64(0, SC["ECID_INFO"], [1, 2, 3]),                    # 3 > info[2]
        kv_arr32(0, SC["ENGINE_MASK"], [1]),                        # engine mask as U32
        kv_arr64(0, SC["ENGINE_MASK"], []),                         # empty engine mask: fine
        kv_arr64(0x20, SC["ENGINE_MASK"], [1]),                     # an engine type past the table: no caps
        kv_arr8(0, SC["GPU_NAME_STRING"], b"x" * 80),               # longer than gpuNameString: truncated
        kv_arr8(0, SC["GPU_NAME_STRING"], b"abc"),                  # no NUL in the value
        kv_arr8(0, SC["GPU_NAME_STRING"], b"long name here\0") + kv_arr8(0, SC["GPU_NAME_STRING"], b"ab\0"),
        kv_imm32(0, SC["CHIP_SUB_REV"], 0x1FF) + kv_imm32(0, SC["GC6_RTD3_TOTAL_BOARD_POWER"], 0x12345),
        kv_seq64(0, SC["BRANDING"], [0x1FF]) + kv_arr8(0, SC["BRANDING"], b"x"),  # LOCAL U64 key as U8
        kv_imm32(0, SC["FB_REGION_COUNT"], 2) + kv_imm32(1, SC["FB_REGION_FLAGS"], 0xFFFFFFFF)
        + kv_imm32(2, SC["FB_REGION_FLAGS"], 1),
        kv_imm32(0, SC["FB_REGION_COUNT"], 1) + kv_imm32(0, SC["FB_REGION_COUNT"], 0) + kv_imm32(0, SC["FB_REGION_TAG"], 1),
        [kv_ins(6, 0, 1, 0)],                                       # invalid opcode
        kv_seq64(0, SC["FB_LENGTH"], [1, 2])[:2],                   # truncated: OUT_OF_RANGE
        base[:len(base) // 2] + kv_seq64(0, SC["SKU_BOARD_ID"], [1]) + base[len(base) // 2:],  # stops halfway
        kv_seq32(0, SC["VGX_VERSION"], [7, 8]),                     # VGX then an unknown key 0x211
        kv_seq64(0, SC["PDI"], [0]),                                # PDI 0 still marks it valid
    ]
    out += bad
    # one stream per flag bit, so every bit lands in its own field
    for name, (hi, lo) in sorted(SC_BITS.items()):
        key = max((k for k in SC if name.startswith(k + "_IS_")), key=len)
        if key == "FB_REGION_FLAGS":
            out.append(kv_imm32(0, SC["FB_REGION_COUNT"], 1) + kv_imm32(0, SC[key], 1 << lo))
        elif key == "MISC_FEATURES" or key == "BRANDING" or key == "POWER_FEATURES":
            out.append(kv_seq64(0, SC[key], [1 << lo]))
        else:
            out.append(kv_imm32(0, SC[key], 1 << lo))
    r = random.Random(0x5C_620)
    u32_keys = ["SKU_BOARD_ID", "SKU_CONFIG_VERSION", "SKU_BUSINESS_CYCLE", "CHIP_SUB_REV", "EMULATION_REV1",
                "GC6_RTD3_TOTAL_BOARD_POWER", "GC6_RTD3_PERST_DELAY", "VBIOS_SUB_VENDOR", "VBIOS_SUB_DEVICE",
                "VBIOS_REVISION", "VBIOS_OEM_REVISION", "SRIOV_MAX_GFID", "VGX_VERSION", "INTERNAL_CLIENT_HANDLE",
                "INTERNAL_DEVICE_HANDLE", "INTERNAL_SUBDEVICE_HANDLE"]
    u64_keys = ["PDI", "BRANDING", "MISC_FEATURES", "POWER_FEATURES", "FB_LENGTH", "BAR1_PDE_BASE", "BAR2_PDE_BASE",
                "VMMU_SEGMENT_SIZE", "WPR_LAYOUT_NON_WPR_HEAP_OFFSET", "WPR_LAYOUT_FRTS_OFFSET", "SRIOV_BAR0_SIZE",
                "SRIOV_BAR1_SIZE", "SRIOV_BAR2_SIZE"]
    u32_idx = ["FB_REGION_PERFORMANCE", "FB_REGION_FLAGS", "FB_REGION_TAG"]
    u64_idx = ["FB_REGION_BASE", "FB_REGION_LIMIT", "FB_REGION_RESERVED"]
    byte_keys = ["GPU_NAME_STRING", "GPU_SHORT_NAME_STRING", "GPU_GID_SHA1", "CHIP_SKU", "CHIP_SKU_MODIFIER",
                 "PROJECT", "PROJECT_SKU", "PROJECT_SKU_MODIFIER", "CDP"]
    any_key = sorted(set(SC.values())) + [0x0777, 0x2009]
    for _ in range(80):
        regions = r.randrange(17)
        w = kv_imm32(0, SC["FB_REGION_COUNT"], regions) if r.randrange(4) else []
        for _ in range(r.randrange(1, 14)):
            shape = r.randrange(20)
            val32 = lambda: r.choice([0, 1, r.getrandbits(8), r.getrandbits(16), r.getrandbits(32)])
            val64 = lambda: r.choice([0, 1, r.getrandbits(11), r.getrandbits(64)])
            if shape < 4:
                ks = r.sample(u32_keys, 1)
                w += kv_imm32(0, SC[ks[0]], val32()) if r.randrange(2) else kv_seq32(0, SC[ks[0]], [val32()])
            elif shape < 8:
                w += kv_seq64(0, SC[r.choice(u64_keys)], [val64()])
            elif shape < 10:
                w += kv_seq32(r.randrange(max(regions, 1) + 1), SC[r.choice(u32_idx)], [val32()])
            elif shape < 12:
                w += kv_seq64(r.randrange(max(regions, 1) + 1), SC[r.choice(u64_idx)], [val64()])
            elif shape < 15:
                n = r.choice([0, 1, 2, 5, 9, 16, 70, r.randrange(300)])
                data = bytes(r.choice([0, r.randrange(0x20, 0x7F), r.randrange(0x20, 0x7F)]) for _ in range(n))
                w += kv_arr8(0, SC[r.choice(byte_keys)], data)
            elif shape == 15:
                w += kv_arr64(0, SC["ECID_INFO"], [val64() for _ in range(r.randrange(3))])
            elif shape == 16:
                w += kv_arr64(r.randrange(0x18), SC["ENGINE_MASK"],
                              [r.choice([0, r.getrandbits(64), 1 << r.randrange(64), 0xFF]) for _ in range(r.randrange(25))])
            else:  # anything: wrong shapes, unknown keys
                key, idx = r.choice(any_key), r.choice([0, 1, r.randrange(0x1000)])
                kind = r.randrange(4)
                if kind == 0:
                    w += kv_imm32(idx, key, val32())
                elif kind == 1:
                    w += kv_seq64(idx, key, [val64()])
                elif kind == 2:
                    w += kv_arr8(idx, key, bytes(r.randrange(3)))
                else:
                    w += kv_arr32(idx, key, [val32() for _ in range(r.randrange(3))])
        out.append(w)
    return out


def static_excerpts(ref: Path) -> tuple[str, str]:
    sc = (ref / "src/nvidia/inc/kernel/gpu/gsp/gsp_static_config.h").read_text()
    st = (ref / "src/nvidia/src/libraries/nvport/string/string_generic.c").read_text()
    et = (ref / "src/nvidia/src/kernel/gpu/gpu_engine_type.c").read_text()
    kg = (ref / "src/nvidia/src/kernel/gpu/gsp/kernel_gsp.c").read_text()
    types = "\n".join([
        "/* gsp_static_config.h, verbatim */",
        excerpt(sc, "typedef struct\n{\n    NvU64 info[2];\n} EcidManufacturingInfo;", "} GspStaticConfigInfo;"),
        "/* nvport/string/string_generic.c, verbatim */",
        "NvLength\n" + excerpt(st, "portStringLengthSafe\n(", "\n}\n"),
        "NvLength\n" + excerpt(st, "portStringCopy\n(", "\n}\n"),
        "/* gpu_engine_type.c, verbatim */",
        excerpt(et, "#define _NV_ENGINE_MAPPINGS(", "#define NV_MAP_NOTHING(_nv2080, _rm, _gmc)\n"),
        excerpt(et, "RM_ENGINE_TYPE gpuGetRmEngineTypeFromGMCEngineId_IMPL(", "\n}\n"),
        excerpt(et, "void gpuGetRmEngineTypeCapsFromGMCEngineIdMasks_IMPL(", "\n}\n"),
    ])
    funcs = "\n".join([
        "/* kernel_gsp.c, verbatim */",
        excerpt(kg, "typedef struct _kgspStaticInfoKeyHandlerContext", "} kgspStaticInfoKeyHandlerContext;"),
        excerpt(kg, "static NvBool\n_kgspStaticInfoKeyHandler(", "\n}\n"),
        excerpt(kg, "static NV_STATUS _kgspDecodeGspStaticInfo(OBJGPU *pGpu, NvU64 *pKVData, NvU64 kvLimit)\n{",
                "\n}\n"),
    ])
    return types + "\n", funcs


SHIM_NVPORT_STATIC = """#pragma once
#include <string.h>
#define portMemSet(p, v, n) memset((p), (v), (n))
#define portMemCopy(d, dn, s, sn) memcpy((d), (s), (sn))
NvLength portStringLengthSafe(const char *str, NvLength maxLength);
NvLength portStringCopy(char *dest, NvLength destSize, const char *src, NvLength srcSize);
"""


def run_static(ref: Path, streams):
    types, funcs = static_excerpts(ref)
    flat, offs = [], []
    for s in streams:
        offs.append((len(flat), len(s)))
        flat += s
    with tempfile.TemporaryDirectory() as tmp:
        t = Path(tmp)
        (t / "nvport").mkdir()
        (t / "utils").mkdir()
        (t / "nvport/nvport.h").write_text(SHIM_NVPORT_STATIC)
        (t / "utils/nvassert.h").write_text(SHIM_ASSERT)
        (t / "utils/nvprintf.h").write_text(SHIM_PRINTF)
        (t / "static_types.h").write_text(types)
        (t / "static_functions.h").write_text(funcs)
        (t / "static_streams.h").write_text(
            "static const NvU64 STREAM_WORDS[] = {" + ", ".join(f"{x:#x}ULL" for x in flat) + (", 0" if not flat else "")
            + "};\nstatic const unsigned STREAMS[][2] = {" + ", ".join(f"{{{a}, {b}}}" for a, b in offs) + "};\n")
        exe = t / "static"
        cmd = ["cc", "-std=gnu11", "-O1", "-w", "-DNVCPU_X86_64=1", "-DNV_UNIX=1", "-DNV_LINUX=1", "-I", str(t)]
        for d in INCLUDE_DIRS:
            cmd += ["-I", str(ref / d)]
        cmd += ["-o", str(exe), str(ROOT / "tools/oracle_ga10x_gsp620_static.c"),
                str(ref / "src/nvidia/src/libraries/nvkv/nvkv.c")]
        subprocess.run(cmd, check=True)
        out = subprocess.run([str(exe)], check=True, capture_output=True, text=True).stdout
    cases, cur, emap = [], None, []
    for line in out.splitlines():
        k, *v = line.split()
        if k == "S":
            cur = {"status": int(v[0]), "fields": []}
        elif k == "F":
            cur["fields"].append((int(v[0]), int(v[1])))
        elif k == "E":
            cases.append(cur)
        elif k == "M":
            emap.append(tuple(int(x) for x in v))
    return cases, emap


def render_static(streams, cases, emap) -> str:
    r = ["", "// ---- GSP_INIT static info ----", "",
         "/// Flattened GspStaticConfigInfo fields in the order tools/oracle_ga10x_gsp620_static.c prints them.",
         "pub const STATIC_FIELDS: &[(&str, usize)] = &["]
    r += [f'    ("{n}", {c}),' for n, c in STATIC_FIELDS]
    r += ["];", "",
          "/// A static-info response stream, NVIDIA's decode status and every non-zero flattened field (index, value).",
          "pub struct StaticCase {", "    pub kv: &'static [u64],", "    pub status: u32,",
          "    pub fields: &'static [(u16, u64)],", "}", "", "#[rustfmt::skip]", "pub const STATIC: &[StaticCase] = &["]
    for s, c in zip(streams, cases):
        r.append(f"    StaticCase {{ kv: &[{hexes(s)}], status: {c['status']:#x}, fields: &["
                 + ", ".join(f"({i}, {v:#x})" for i, v in c["fields"]) + "] },")
    r += ["];", "", "/// gpuGetRmEngineTypeFromGMCEngineId: every (GMC engine type, index) with an RM engine type.",
          "#[rustfmt::skip]", "pub const GMC_ENGINE_TO_RM: &[(u32, u32, u32)] = &["]
    r += [f"    ({t}, {i}, {m})," for t, i, m in emap]
    r += ["];", "", "/// Every `NVGMC_SC_*` number in gmcapi_gsp_config*.h (keys and the FB_REGION_TAG values).",
          "pub const SC_KEYS: &[(&str, u64)] = &["]
    r += [f'    ("{n}", {v:#06x}),' for n, v in SC.items()]
    r += ["];", "", "/// Every `NVGMC_SC_*` bitfield (hi, lo).", "pub const SC_BITS: &[(&str, u32, u32)] = &["]
    r += [f'    ("{n}", {h}, {l}),' for n, (h, l) in SC_BITS.items()]
    r.append("];")
    return "\n".join(r) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--root", type=Path, default=Path(os.environ.get("NV_OGKM_620", DEFAULT_REF)))
    ap.add_argument("--check", action="store_true", help="fail if the vectors file is out of date")
    args = ap.parse_args()
    if not (args.root / "version.mk").is_file():
        # Exit 2 = skipped (tools/validate_all.sh convention): the committed vectors still run in cargo test.
        print(f"SKIP: no open-gpu-kernel-modules {EXPECTED_TAG} checkout at {args.root} (set NV_OGKM_620)")
        return 2
    m = re.search(r"NVIDIA_VERSION\s*=\s*(\S+)", (args.root / "version.mk").read_text())
    tag = m.group(1) if m else "?"
    if tag != EXPECTED_TAG:
        print(f"{args.root}: version {tag}, expected {EXPECTED_TAG}", file=sys.stderr)
        return 2
    scns = scenarios()
    sc_defs(args.root)
    streams = static_streams()
    text = render(scns, run(args.root, scns), tag) + render_static(streams, *run_static(args.root, streams))
    if args.check:
        if not OUT.exists() or OUT.read_text() != text:
            print(f"{OUT} is out of date; run tools/oracle_ga10x_gsp620_init.py", file=sys.stderr)
            return 1
        print(f"{OUT.name}: up to date ({len(scns)} scenarios, {len(streams)} static-info streams)")
        return 0
    OUT.write_text(text)
    print(f"wrote {OUT} ({len(scns)} scenarios, {len(streams)} static-info streams)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
