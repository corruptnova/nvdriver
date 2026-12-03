#!/usr/bin/env python3
"""Layouts and constants of the GSP-RM 620.73.04 boot ABI, read by compiling NVIDIA's own headers.

The GA10x/AD10x path boots GSP-RM 620.73.04 (reports/r620-gsp-ada/PLAN.md). Every structure offset,
size and constant the Rust side (`src/nvidia/src/gpu/ga10x_gsp620.rs`) uses is printed here by a C probe
compiled against NVIDIA's open-gpu-kernel-modules at tag 620.73.04, and written to
`src/nvidia/src/gpu/ga10x_gsp620_vectors.rs`. The Rust tests compare the module against that file.

A second probe compiles NVIDIA's `src/nvidia/src/libraries/msgq/msgq.c` itself, unmodified, with
`tools/oracle_ga10x_gsp620_msgq.c`, and records what its queue calls return, read and write over scripted
scenarios (including pointer wrap at 2^32); the Rust ring code replays them.

Headers are included unmodified. The one exception is `message_queue_priv.h`: it pulls in the
Confidential Computing and memory allocator headers. Its `GSP_MSG_QUEUE_ENCRYPTION_TAG`,
`GSP_MSG_QUEUE_ELEMENT` and size macros are copied verbatim (the text between the two typedefs and the
macros below them) and compiled.

Usage:
  python3 tools/oracle_ga10x_gsp620.py [--root target/ref-ogkm/620.73.04] [--check]
"""
import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_REF = ROOT / "target/ref-ogkm/620.73.04"
OUT = ROOT / "src/nvidia/src/gpu/ga10x_gsp620_vectors.rs"
EXPECTED_TAG = "620.73.04"

INCLUDE_DIRS = (
    "src/common/sdk/nvidia/inc",
    "src/common/inc",
    "src/nvidia/inc",
    "src/nvidia/inc/kernel",
    "src/nvidia/inc/libraries",
    "src/nvidia/arch/nvalloc/common/inc",
    "src/nvidia/interface",
    "src/nvidia/generated",  # rmconfig.h / g_rmconfig_private.h as NVIDIA generated them for this tag
)

# (name, C expression) printed as unsigned 64-bit values.
FACTS = [
    # GSP_ARGUMENTS_CACHED (gsp_init_args.h)
    ("GSP_ARGS_SIZE", "sizeof(GSP_ARGUMENTS_CACHED)"),
    ("GSP_ARGS_MAGIC", "GSP_ARGUMENTS_MAGIC_VALUE"),
    ("GSP_ARGS_OFF_MAGIC", "offsetof(GSP_ARGUMENTS_CACHED, magic)"),
    ("GSP_ARGS_OFF_SIZE", "offsetof(GSP_ARGUMENTS_CACHED, size)"),
    ("GSP_ARGS_OFF_FLAGS", "offsetof(GSP_ARGUMENTS_CACHED, flags)"),
    ("GSP_ARGS_OFF_MQ", "offsetof(GSP_ARGUMENTS_CACHED, messageQueueInitArguments)"),
    ("GSP_ARGS_OFF_SR", "offsetof(GSP_ARGUMENTS_CACHED, srInitArguments)"),
    ("GSP_ARGS_OFF_GPU_INSTANCE", "offsetof(GSP_ARGUMENTS_CACHED, gpuInstance)"),
    ("GSP_ARGS_OFF_PROFILER", "offsetof(GSP_ARGUMENTS_CACHED, profilerArgs)"),
    ("GSP_ARGS_OFF_SYSMEM_HEAP", "offsetof(GSP_ARGUMENTS_CACHED, sysmemHeapArgs)"),
    ("GSP_ARGS_OFF_STATE_MONITOR", "offsetof(GSP_ARGUMENTS_CACHED, rmStateMonitorBufferArgs)"),
    ("GSP_ARGS_OFF_BINDATA", "offsetof(GSP_ARGUMENTS_CACHED, bindataArgs)"),
    ("GSP_ARGS_OFF_VBIOS_OVERRIDE", "offsetof(GSP_ARGUMENTS_CACHED, vbiosOverrideArgs)"),
    ("GSP_ARGS_OFF_CTXSW_DUMP", "offsetof(GSP_ARGUMENTS_CACHED, ctxswDumpArgs)"),
    ("GSP_ARGS_FLAG_IN_PM_TRANSITION", "GSP_ARGUMENTS_FLAG_IN_PM_TRANSITION"),
    ("GSP_ARGS_FLAG_STACK_IN_DMEM", "GSP_ARGUMENTS_FLAG_STACK_IN_DMEM"),
    # MESSAGE_QUEUE_INIT_ARGUMENTS
    ("MQ_ARGS_SIZE", "sizeof(MESSAGE_QUEUE_INIT_ARGUMENTS)"),
    ("MQ_ARGS_OFF_FLAGS", "offsetof(MESSAGE_QUEUE_INIT_ARGUMENTS, flags)"),
    ("MQ_ARGS_OFF_SHARED_MEM", "offsetof(MESSAGE_QUEUE_INIT_ARGUMENTS, sharedMemPhysAddr)"),
    ("MQ_ARGS_OFF_CMDQ", "offsetof(MESSAGE_QUEUE_INIT_ARGUMENTS, cmdQueueOffset)"),
    ("MQ_ARGS_OFF_STATQ", "offsetof(MESSAGE_QUEUE_INIT_ARGUMENTS, statQueueOffset)"),
    ("MQ_ARGS_OFF_ELEM_HDR_SIZE", "offsetof(MESSAGE_QUEUE_INIT_ARGUMENTS, queueElementHdrSize)"),
    ("MQ_ARGS_OFF_ELEM_SIZE_MIN", "offsetof(MESSAGE_QUEUE_INIT_ARGUMENTS, queueElementSizeMin)"),
    ("MQ_ARGS_OFF_ELEM_SIZE_MAX", "offsetof(MESSAGE_QUEUE_INIT_ARGUMENTS, queueElementSizeMax)"),
    ("MQ_ARGS_OFF_HDR_ALIGN", "offsetof(MESSAGE_QUEUE_INIT_ARGUMENTS, queueHeaderAlign)"),
    ("MQ_ARGS_OFF_ELEM_ALIGN", "offsetof(MESSAGE_QUEUE_INIT_ARGUMENTS, queueElementAlign)"),
    ("MQ_ARGS_OFF_PTE_COUNT", "offsetof(MESSAGE_QUEUE_INIT_ARGUMENTS, pageTableEntryCount)"),
    ("SR_ARGS_SIZE", "sizeof(GSP_SR_INIT_ARGUMENTS)"),
    # msgqTxHeader (msgq_priv.h)
    ("MSGQ_VERSION_MAJOR", "MSGQ_VERSION_MAJOR"),
    ("MSGQ_VERSION_MINOR", "MSGQ_VERSION_MINOR"),
    ("MSGQ_TX_HEADER_SIZE", "sizeof(msgqTxHeader)"),
    ("MSGQ_TX_OFF_VERSION_MAJOR", "offsetof(msgqTxHeader, versionMajor)"),
    ("MSGQ_TX_OFF_VERSION_MINOR", "offsetof(msgqTxHeader, versionMinor)"),
    ("MSGQ_TX_OFF_SIZE", "offsetof(msgqTxHeader, size)"),
    ("MSGQ_TX_OFF_MSG_SIZE", "offsetof(msgqTxHeader, msgSize)"),
    ("MSGQ_TX_OFF_MSG_COUNT", "offsetof(msgqTxHeader, msgCount)"),
    ("MSGQ_TX_OFF_ENTRY_OFF", "offsetof(msgqTxHeader, entryOff)"),
    ("MSGQ_MSG_SIZE_MIN", "MSGQ_MSG_SIZE_MIN"),
    ("MSGQ_META_MIN_ALIGN", "MSGQ_META_MIN_ALIGN"),
    ("MSGQ_META_MAX_ALIGN", "MSGQ_META_MAX_ALIGN"),
    # GSP_MSG_QUEUE_ELEMENT (message_queue_priv.h, verbatim excerpt)
    ("ELEM_OFF_MCTP_MAGIC", "offsetof(GSP_MSG_QUEUE_ELEMENT, mctpMagic)"),
    ("ELEM_OFF_MCTP_PAYLOAD_SIZE", "offsetof(GSP_MSG_QUEUE_ELEMENT, mctpPayloadSize)"),
    ("ELEM_OFF_MCTP_HEADER", "offsetof(GSP_MSG_QUEUE_ELEMENT, mctpHeader)"),
    ("ELEM_OFF_NVDM_HEADER", "offsetof(GSP_MSG_QUEUE_ELEMENT, nvdmHeader)"),
    ("ELEM_OFF_NOENC_NVDM_PAYLOAD_SIZE", "offsetof(GSP_MSG_QUEUE_ELEMENT, noEncryption.nvdmPayloadSize)"),
    ("ELEM_OFF_NOENC_RESERVED", "offsetof(GSP_MSG_QUEUE_ELEMENT, noEncryption.reserved)"),
    ("ELEM_OFF_NOENC_PAYLOAD", "offsetof(GSP_MSG_QUEUE_ELEMENT, noEncryption.payload)"),
    ("ELEM_SIZE_NO_ENCRYPTION", "GSP_MSG_QUEUE_ELEMENT_SIZE_NO_ENCRYPTION"),
    ("ELEM_SIZE_WITH_ENCRYPTION", "GSP_MSG_QUEUE_ELEMENT_SIZE_WITH_ENCRYPTION"),
    ("MCTP_MAGIC", "MCTP_MAGIC"),
    ("MCTP_MAGIC_SEEN", "MCTP_MAGIC_SEEN"),
    # mctp_format.h / nvdm_format.h
    ("MCTP_TRANSPORT_SINGLE", "mctpCreateTransportHeader(1, 1, 0, 0, 0)"),
    ("MCTP_NVDM_RM_RPC", "mctpCreateNvdmHeader(NVDM_TYPE_RM_RPC)"),
    ("MCTP_NVDM_GMCAPI", "mctpCreateNvdmHeader(NVDM_TYPE_GMCAPI)"),
    ("NVDM_TYPE_RM_RPC", "NVDM_TYPE_RM_RPC"),
    ("NVDM_TYPE_GMCAPI", "NVDM_TYPE_GMCAPI"),
    ("MCTP_VENDOR_ID_NV", "MCTP_MSG_HEADER_VENDOR_ID_NV"),
    # GspFwWprMetaV1 (gsp_fw_wpr_meta_v1.h)
    ("WPR_META_V1_SIZE", "sizeof(GspFwWprMetaV1)"),
    ("WPR_META_V1_OFF_PAGING_CONFIG", "offsetof(GspFwWprMetaV1, pagingConfig)"),
    ("WPR_META_V1_OFF_VF_PARTITION_COUNT", "offsetof(GspFwWprMetaV1, gspFwHeapVfPartitionCount)"),
    ("WPR_META_V1_OFF_HEAP_SIZE", "offsetof(GspFwWprMetaV1, gspFwHeapSize)"),
    ("WPR_META_V1_OFF_VERIFIED", "offsetof(GspFwWprMetaV1, verified)"),
    ("WPR_ALIGNMENT", "WPR_ALIGNMENT"),
    # gsp_fw_heap.h (baremetal LIBOS3; the Ada HAL values are listed in the Rust module)
    ("HEAP_OS_SIZE_LIBOS3_BAREMETAL", "GSP_FW_HEAP_PARAM_OS_SIZE_LIBOS3_BAREMETAL"),
    ("HEAP_SIZE_PER_GB", "GSP_FW_HEAP_PARAM_SIZE_PER_GB"),
    ("HEAP_CLIENT_ALLOC_SIZE", "GSP_FW_HEAP_PARAM_CLIENT_ALLOC_SIZE"),
    ("HEAP_UCODE_RECLAIM_GA10X", "GSP_FW_HEAP_PARAM_UCODE_RECLAIM_GA10X"),
    ("HEAP_BASE_RM_SIZE_TU10X", "GSP_FW_HEAP_PARAM_BASE_RM_SIZE_TU10X"),
    ("HEAP_LIBOS3_BAREMETAL_MIN_MB", "GSP_FW_HEAP_SIZE_OVERRIDE_LIBOS3_BAREMETAL_MIN_MB"),
    ("HEAP_LIBOS3_BAREMETAL_MAX_MB", "GSP_FW_HEAP_SIZE_OVERRIDE_LIBOS3_BAREMETAL_MAX_MB"),
    # ucodes_<family>.bin header (bin_data_pvt.h, verbatim excerpt)
    ("UCODES_MAGIC", "BINDATA_UCODES_BIN_MAGIC"),
    ("UCODES_VERSION", "BINDATA_UCODES_BIN_VERSION"),
    ("UCODES_HEADER_SIZE", "sizeof(BINDATA_UCODES_BIN_HEADER)"),
    ("UCODES_OFF_NUM_ENTRIES", "offsetof(BINDATA_UCODES_BIN_HEADER, numEntries)"),
    ("UCODES_OFF_FINGERPRINT", "offsetof(BINDATA_UCODES_BIN_HEADER, fingerprint)"),
    # dev_gsp.h (AD102 uses the TU102 HAL `gpuGetGspMsgQueueRegisters_TU102`)
    ("REG_QUEUE_HEAD0", "NV_PGSP_QUEUE_HEAD(0)"),
    ("REG_QUEUE_TAIL0", "NV_PGSP_QUEUE_TAIL(0)"),
    ("REG_MSGQ_HEAD0", "NV_PGSP_MSGQ_HEAD(0)"),
    ("REG_MSGQ_TAIL0", "NV_PGSP_MSGQ_TAIL(0)"),
    # GMCAPI_HEADER (gmcapi_base.h) and the commands of gmcapi_table.h
    ("GMCAPI_HDR_SIZE", "sizeof(GMCAPI_HEADER)"),
    ("GMCAPI_HDR_OFF_COMMAND", "offsetof(GMCAPI_HEADER, command)"),
    ("GMCAPI_HDR_OFF_SIZE", "offsetof(GMCAPI_HEADER, size)"),
    ("GMCAPI_HDR_OFF_SEQUENCE", "offsetof(GMCAPI_HEADER, sequence)"),
    ("GMCAPI_HDR_OFF_MAX_RESPONSE", "offsetof(GMCAPI_HEADER, request.max_response_size)"),
    ("GMCAPI_HDR_OFF_STATUS", "offsetof(GMCAPI_HEADER, response.status)"),
    ("GMCAPI_HDR_OFF_RESERVED", "offsetof(GMCAPI_HEADER, reserved)"),
    ("GMCAPI_HDR_OFF_DATA", "offsetof(GMCAPI_HEADER, data)"),
    ("GMCAPI_FLAGS_RESPONSE", "GMCAPI_HEADER_COMMAND_FLAGS_RESPONSE"),
    ("GMCAPI_COMMAND_ID_MASK", "GMCAPI_HEADER_COMMAND_ID_MASK"),
    ("GMCAPI_CMD_GSP_INIT", "GMCAPI_CMD_GSP_INIT"),
    ("GMCAPI_CMD_EXEC_GENERIC_BOOTLOADER", "GMCAPI_CMD_EXEC_GENERIC_BOOTLOADER"),
    ("GMCAPI_CMD_EXEC_HS_BINARY", "GMCAPI_CMD_EXEC_HS_BINARY"),
    ("GMCAPI_CMD_GSP_SUSPEND", "GMCAPI_CMD_GSP_SUSPEND"),
    ("GMCAPI_CMD_GSP_RESUME_DONE", "GMCAPI_CMD_GSP_RESUME_DONE"),
    ("GMCAPI_CMD_MMU_FAULT_QUEUED", "GMCAPI_CMD_MMU_FAULT_QUEUED"),
    ("GMCAPI_CMD_GR_GET_GOLDEN_CTX_IMAGE_INFO", "GMCAPI_CMD_GR_GET_GOLDEN_CTX_IMAGE_INFO"),
    ("GMCAPI_CMD_GR_COPY_GOLDEN_CTX_IMAGE", "GMCAPI_CMD_GR_COPY_GOLDEN_CTX_IMAGE"),
    # GspLoadExecHsBinaryParams (rmgspseq.h)
    ("HS_PARAMS_SIZE", "sizeof(GspLoadExecHsBinaryParams)"),
    ("HS_OFF_IMEM_PHYS", "offsetof(GspLoadExecHsBinaryParams, imemPhysAddr)"),
    ("HS_OFF_DMEM_PHYS", "offsetof(GspLoadExecHsBinaryParams, dmemPhysAddr)"),
    ("HS_OFF_IMEM_VA", "offsetof(GspLoadExecHsBinaryParams, ucodeImemVA)"),
    ("HS_OFF_IMEM_PA", "offsetof(GspLoadExecHsBinaryParams, ucodeImemPA)"),
    ("HS_OFF_IMEM_SIZE", "offsetof(GspLoadExecHsBinaryParams, ucodeImemSize)"),
    ("HS_OFF_DMEM_VA", "offsetof(GspLoadExecHsBinaryParams, ucodeDmemVA)"),
    ("HS_OFF_DMEM_PA", "offsetof(GspLoadExecHsBinaryParams, ucodeDmemPA)"),
    ("HS_OFF_DMEM_SIZE", "offsetof(GspLoadExecHsBinaryParams, ucodeDmemSize)"),
    ("HS_OFF_SIG_DMEM", "offsetof(GspLoadExecHsBinaryParams, hsSigDmemAddr)"),
    ("HS_OFF_ENGINE_ID_MASK", "offsetof(GspLoadExecHsBinaryParams, engineIdMask)"),
    ("HS_OFF_UCODE_ID", "offsetof(GspLoadExecHsBinaryParams, ucodeId)"),
]


def excerpt(text: str, start: str, end: str) -> str:
    i = text.index(start)
    j = text.index(end, i) + len(end)
    return text[i:j]


def macros(text: str, prefix: str) -> str:
    """Every `#define` starting with `prefix`, with its backslash-continued lines, verbatim."""
    out, take = [], False
    for line in text.splitlines():
        if line.startswith(prefix):
            take = True
        if take:
            out.append(line)
            take = line.rstrip().endswith("\\")
    return "\n".join(out)


def build_probe(ref: Path) -> str:
    mq = (ref / "src/nvidia/inc/kernel/gpu/gsp/message_queue_priv.h").read_text()
    mq_part = excerpt(mq, "typedef struct GSP_MSG_QUEUE_ENCRYPTION_TAG", "GSP_MSG_QUEUE_ELEMENT;")
    mq_macros = macros(mq, "#define GSP_MSG_QUEUE_ELEMENT_")
    bd = (ref / "src/nvidia/src/kernel/core/bin_data_pvt.h").read_text()
    bd_part = excerpt(bd, "typedef struct BINDATA_UCODES_BIN_HEADER", "} BINDATA_UCODES_BIN_HEADER;")
    lines = [
        "#include <stdio.h>",
        "#include <stddef.h>",
        '#include "nvtypes.h"',
        '#include "nvmisc.h"',
        '#include "nvctassert.h"',
        '#include "gpu/gsp/gsp_init_args.h"',
        '#include "msgq/msgq_priv.h"',
        '#include "mctp_format.h"',
        '#include "nvdm_format.h"',
        '#include "gsp/gsp_fw_wpr_meta_v1.h"',
        '#include "gpu/gsp/gsp_fw_heap.h"',
        '#include "published/turing/tu102/dev_gsp.h"',
        '#include "nvstatus.h"',
        '#include "gmcapi/gmcapi_base.h"',
        '#include "rmgspseq.h"',
        "/* message_queue_priv.h, verbatim */",
        mq_part,
        mq_macros,
        "/* bin_data_pvt.h, verbatim */",
        bd_part,
        "int main(void) {",
    ]
    for name, expr in FACTS:
        lines.append(f'    printf("%s %llu\\n", "{name}", (unsigned long long)({expr}));')
    lines += ["    return 0;", "}"]
    return "\n".join(lines) + "\n"


def run_probe(ref: Path) -> dict[str, int]:
    with tempfile.TemporaryDirectory() as tmp:
        src = Path(tmp) / "probe.c"
        exe = Path(tmp) / "probe"
        src.write_text(build_probe(ref))
        cmd = ["cc", "-std=gnu11", "-w", "-DNVCPU_X86_64=1", "-DNV_UNIX=1", "-DNV_LINUX=1"]
        for d in INCLUDE_DIRS:
            cmd += ["-I", str(ref / d)]
        cmd += ["-I", str(ref / "src/common/inc/swref")]
        cmd += ["-o", str(exe), str(src)]
        subprocess.run(cmd, check=True)
        out = subprocess.run([str(exe)], check=True, capture_output=True, text=True).stdout
    return {k: int(v) for k, v in (line.split() for line in out.splitlines())}


SHIM_NVPORT = """#include <string.h>
#define portMemSet(p, v, n) memset((p), (v), (n))
#define portMemCopy(d, dn, s, sn) memcpy((d), (s), (sn))
#define portAtomicMemoryFenceStore() __atomic_thread_fence(__ATOMIC_SEQ_CST)
#define portAtomicMemoryFenceLoad() __atomic_thread_fence(__ATOMIC_SEQ_CST)
#define portAtomicMemoryFenceFull() __atomic_thread_fence(__ATOMIC_SEQ_CST)
"""
SHIM_CORE = """#include "msgq/msgq.h"
NvU32 osGpuReadReg032(OBJGPU *pGpu, NvU32 addr);
void osGpuWriteReg032(OBJGPU *pGpu, NvU32 addr, NvU32 value);
"""


def run_msgq(ref: Path) -> dict[str, list[tuple[int, ...]]]:
    with tempfile.TemporaryDirectory() as tmp:
        t = Path(tmp)
        (t / "nvport").mkdir()
        (t / "core").mkdir()
        # Stand-ins for the RM core headers msgq.c includes: memset/memcpy, fences, the register hooks.
        (t / "nvport/nvport.h").write_text(SHIM_NVPORT)
        (t / "core/core.h").write_text(SHIM_CORE)
        exe = t / "msgq"
        cmd = ["cc", "-std=gnu11", "-O1", "-w", "-DNVCPU_X86_64=1", "-DNV_UNIX=1", "-DNV_LINUX=1", "-I", str(t)]
        for d in INCLUDE_DIRS:
            cmd += ["-I", str(ref / d)]
        cmd += ["-o", str(exe), str(ref / "src/nvidia/src/libraries/msgq/msgq.c"),
                str(ROOT / "tools/oracle_ga10x_gsp620_msgq.c")]
        subprocess.run(cmd, check=True)
        out = subprocess.run([str(exe)], check=True, capture_output=True, text=True).stdout
    rows: dict[str, list[tuple[int, ...]]] = {"C": [], "L": [], "T": [], "R": []}
    for line in out.splitlines():
        k, *v = line.split()
        rows[k].append(tuple(int(x) for x in v))
    return rows


MSGQ_TABLES = [
    ("C", "MSGQ_CREATE", "(u32, u32, u32, u32, i32, u32, u32)",
     "msgqTxCreate(size, msgSize, hdrAlign, entryAlign) -> (ret, msgCount, entryOff)"),
    ("L", "MSGQ_LINK", "(u32, u32, u32, u16, u32, i32)",
     "msgqRxLink(0x8000, 0x1000) on a header (size, msgSize, entryOff, versionMajor, msgCount) -> ret"),
    ("T", "MSGQ_TX", "RingRow",
     "tx (op, n, reg, ret, reads, wrote, txWritePtr, txReadPtr, txFree); msgCount 7"),
    ("R", "MSGQ_RX", "RingRow",
     "rx (op, n, reg, ret, reads, wrote, rxWritePtr, rxReadPtr, rxAvail); msgCount 7"),
]


def render(facts: dict[str, int], tag: str, msgq: dict[str, list[tuple[int, ...]]]) -> str:
    rows = [
        "// Generated by tools/oracle_ga10x_gsp620.py; do not edit.",
        f"//! GSP-RM {tag} boot ABI: values printed by a C probe compiled against NVIDIA's open-gpu-kernel-modules",
        f"//! headers at tag {tag}. `ga10x_gsp620_tests.rs` compares `ga10x_gsp620` with these.",
        "",
    ]
    for name, _ in FACTS:
        rows.append(f"pub const {name}: u64 = {facts[name]:#x};")
    rows += ["", "/// One msgq.c ring call: (op, n, reg, ret, reads, wrote, writePtr, readPtr, free or avail).",
             "pub type RingRow = (u8, u32, u32, i64, u8, i64, u32, u32, u32);"]
    for key, name, ty, doc in MSGQ_TABLES:
        rows += ["", f"/// {doc}", "#[rustfmt::skip]", f"pub const {name}: &[{ty}] = &["]
        rows += [f"    ({', '.join(str(x) for x in r)})," for r in msgq[key]]
        rows.append("];")
    return "\n".join(rows) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--root", type=Path, default=Path(os.environ.get("NV_OGKM_620", DEFAULT_REF)))
    ap.add_argument("--check", action="store_true", help="fail if the vectors file is out of date")
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()
    if not (args.root / "version.mk").is_file():
        # Exit 2 = skipped (tools/validate_all.sh convention): the committed vectors still run in cargo test.
        print(f"SKIP: no open-gpu-kernel-modules {EXPECTED_TAG} checkout at {args.root} (set NV_OGKM_620)")
        return 2
    version = (args.root / "version.mk").read_text()
    m = re.search(r"NVIDIA_VERSION\s*=\s*(\S+)", version)
    tag = m.group(1) if m else "?"
    if tag != EXPECTED_TAG:
        print(f"{args.root}: version {tag}, expected {EXPECTED_TAG}", file=sys.stderr)
        return 2
    facts = run_probe(args.root)
    if args.json:
        print(json.dumps(facts, indent=1))
        return 0
    text = render(facts, tag, run_msgq(args.root))
    if args.check:
        if not OUT.exists() or OUT.read_text() != text:
            print(f"{OUT} is out of date; run tools/oracle_ga10x_gsp620.py", file=sys.stderr)
            return 1
        print(f"{OUT.name}: up to date ({len(facts)} values)")
        return 0
    OUT.write_text(text)
    print(f"wrote {OUT} ({len(facts)} values)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
