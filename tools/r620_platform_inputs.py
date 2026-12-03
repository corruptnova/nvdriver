#!/usr/bin/env python3
"""What stock 620.73.04 (open RM) puts in the chipset and ACPI MUX keys of GMCAPI_SET_SYSTEM_INFO on this machine.

NVIDIA's own code, compiled verbatim from an open-gpu-kernel-modules 620.73.04 checkout, runs over this machine's
inputs:

  chipset   clStoreBusTopologyCache_IMPL (chipset_pcie.c, the non-DFS scan), clFindFHBAndGetChipsetInfoIndex_IMPL
            and getSubsystemFromPCIECapabilities (chipset.c), chipsetInfo[] (nvcst.h). PCI config space comes from
            /sys/bus/pci/devices/*/config: 64 bytes per function without root, which covers every read on the path
            this machine takes; a read past what was captured stops the run with NEEDROOT.
  ACPI MUX  _acpiCacheMethodData (acpi_common.c), osCallACPI_MXDM/MXDS (os.c), osCallACPI_MXID (os_stubs.c) and
            nv_acpi_mux_method (nv-acpi.c) over a model of the GPU's ACPI node: its _DOD result and its child Device
            objects (_ADR, MXDM/MXDS results), given on the command line or, for the children, read from sysfs.

The caller (clInitPcie, chipset_pcie.c) is reproduced in main(): Chipset = chipsetInfo[index].chipset and the setup
function runs if there is one. Setup functions are stubs that only record their name: the CL_FLAGS they would set
are not modelled. Evidence category [A]/[E]: NVIDIA's code on recorded inputs, not an observation of the stock
driver.

  python3 tools/r620_platform_inputs.py [--root target/ref-ogkm/620.73.04] [--bdf 0000:01:00.0]
          [--dod 0x80010100 ...] [--child ADR[:MXDM=v][:MXDS=v] ...]
"""
from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
from oracle_ga10x_gsp620_init import DEFAULT_REF, INCLUDE_DIRS, excerpt, macros  # noqa: E402

PCI = Path("/sys/bus/pci/devices")


def excerpts(ref: Path) -> str:
    gen = ref / "src/nvidia/generated"
    chipset_nvoc = (gen / "g_chipset_nvoc.h").read_text()
    cs_info = (ref / "src/nvidia/inc/kernel/platform/chipset/chipset_info.h").read_text()
    nvcst = (ref / "src/nvidia/arch/nvalloc/common/inc/nvcst.h").read_text()
    chipset = (ref / "src/nvidia/src/kernel/platform/chipset/chipset.c").read_text()
    pcie = (ref / "src/nvidia/src/kernel/platform/chipset/chipset_pcie.c").read_text()
    acpi = (ref / "src/nvidia/src/kernel/platform/acpi_common.c").read_text()
    osc = (ref / "src/nvidia/arch/nvalloc/unix/src/os.c").read_text()
    stubs = (ref / "src/nvidia/src/kernel/os/os_stubs.c").read_text()
    nvacpi = (ref / "kernel-open/nvidia/nv-acpi.c").read_text()

    table = excerpt(nvcst, "#define CHIPSET_SETUP_FUNC(name)", '"Unknown",      NULL}\n};')
    setups = sorted(set(re.findall(r"^CHIPSET_SETUP_FUNC\((\w+)\)", table, re.M)))
    setup_bodies = "\n".join(
        f"static NV_STATUS {n}(OBJCL *pCl) {{ (void)pCl; g_setup = \"{n}\"; return NV_OK; }}" for n in setups)
    return "\n".join([
        "/* g_chipset_nvoc.h, verbatim */",
        "typedef struct\n{\n" + excerpt(chipset_nvoc, "    NvU16               deviceID;", "} BUSINFO;"),
        excerpt(chipset_nvoc, "typedef struct BUSTOPOLOGYINFO BUSTOPOLOGYINFO;", "    NvBool bVgaAdapter;\n};"),
        macros(chipset_nvoc, "#define PCI_MAX_BUSES"),
        macros(chipset_nvoc, "#define CL_PCIE_BEGIN"),
        macros(chipset_nvoc, "#define CL_PCIE_CAP "),
        "struct OBJCL { NBADDR FHBAddr; BUSINFO FHBBusInfo; NvU32 Chipset; NBADDR chipsetIDBusAddr;\n"
        "               BUSINFO chipsetIDInfo; PBUSTOPOLOGYINFO pBusTopologyInfo; };",
        "/* chipset_info.h, verbatim */",
        excerpt(cs_info, "typedef struct CSINFO CSINFO;", "CSINFO;"),
        excerpt(cs_info, "struct CSINFO\n{", "};"),
        "static const char *g_setup;",
        "/* nvcst.h, verbatim (setup-function prototypes and chipsetInfo[]) */",
        table,
        setup_bodies,
        "/* chipset.c and chipset_pcie.c, verbatim */",
        excerpt(chipset, "static void getSubsystemFromPCIECapabilities", "\n}\n"),
        excerpt(chipset, "NV_STATUS\nclFindFHBAndGetChipsetInfoIndex_IMPL",
                "    return NV_ERR_NOT_SUPPORTED;\n}\n"),
        excerpt(pcie, "NV_STATUS\nclStoreBusTopologyCache_IMPL\n(",
                "    threadStateResetTimeout(NULL);\n\n    return status;\n}\n"),
        "/* nv-acpi.c, os.c, os_stubs.c, acpi_common.c, verbatim */",
        excerpt(nvacpi, "NV_STATUS NV_API_CALL nv_acpi_mux_method(\n",
                "    kfree(output.pointer);\n    return NV_OK;\n}\n"),
        excerpt(osc, "NV_STATUS osCallACPI_MXDS\n(", "\n}\n"),
        excerpt(osc, "NV_STATUS osCallACPI_MXDM\n(", "\n}\n"),
        excerpt(stubs, "NV_STATUS osCallACPI_MXID(", "\n}\n"),
        excerpt(acpi, "static void\n_acpiCacheMethodData\n(",
                "    pGpu->acpiMethodData.capsMethodData.status = status;\n}\n"),
    ])


HARNESS = r"""
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "nvtypes.h"
#include "nvstatus.h"
#include "nvmisc.h"
#include "nvpcie.h"
#include "nvdevid.h"
#include "jt.h"
#include "nvop.h"
#include "nvacpitypes.h"
#include "gpu/gpu_acpi_data.h"

#define NV_PRINTF(level, ...) ((void)0)
#define NV_ASSERT(x) ((void)0)
#define DBG_BREAKPOINT() ((void)0)
#define portMemSet(p, v, n) memset((p), (v), (n))
#define portMemAllocNonPaged(n) malloc(n)
static void threadStateResetTimeout(void *p) { (void)p; }

typedef struct OBJCL OBJCL;
typedef struct { NvBool bGpuArchIsZeroFb; } GPUARCH_STUB;
typedef struct OBJGPU { GPUARCH_STUB *pGpuArch; ACPI_METHOD_DATA acpiMethodData; } OBJGPU;

/* ---- PCI config space captured from sysfs ---- */
typedef struct { NvU32 domain; NvU8 bus, dev, fn; NvU32 len; const NvU8 *cfg; } DEV;
#include "inputs.h"

static NvU32 rd(const DEV *d, NvU32 off, NvU32 n)
{
    if (off + n > d->len)
    {
        printf("NEEDROOT %04x:%02x:%02x.%x offset 0x%x (captured %u bytes)\n", d->domain, d->bus, d->dev, d->fn,
               off, d->len);
        exit(3);
    }
    NvU32 v = 0;
    for (NvU32 i = 0; i < n; i++)
        v |= (NvU32)d->cfg[off + i] << (8 * i);
    return v;
}
void *osPciInitHandle(NvU32 domain, NvU8 bus, NvU8 slot, NvU8 function, NvU16 *pVendor, NvU16 *pDevice)
{
    for (unsigned i = 0; i < N_DEVS; i++)
    {
        const DEV *d = &DEVS[i];
        if (d->domain == domain && d->bus == bus && d->dev == slot && d->fn == function)
        {
            if (pVendor) *pVendor = (NvU16)rd(d, 0, 2);
            if (pDevice) *pDevice = (NvU16)rd(d, 2, 2);
            return (void *)d;
        }
    }
    return NULL;
}
NvU8 osPciReadByte(void *h, NvU32 off) { return (NvU8)rd(h, off, 1); }
NvU16 osPciReadWord(void *h, NvU32 off) { return (NvU16)rd(h, off, 2); }
NvU32 osPciReadDword(void *h, NvU32 off) { return rd(h, off, 4); }
static void clFreeBusTopologyCache(OBJCL *pCl) { (void)pCl; }
static NV_STATUS _objClScanPcieBusDfs(OBJGPU *g, OBJCL *c, NvU32 d, void *l)
{
    (void)g; (void)c; (void)d; (void)l;
    printf("DFS scan not modelled\n");
    exit(4);
}

/* ---- Linux ACPI, modelled on the GPU node's _DOD and child devices ---- */
typedef unsigned int acpi_status;
typedef void *acpi_handle;
typedef char *acpi_string;
#define AE_OK 0u
#define AE_NOT_FOUND 5u
#define ACPI_SUCCESS(s) ((s) == AE_OK)
#define ACPI_FAILURE(s) ((s) != AE_OK)
#define ACPI_TYPE_INTEGER 1
#define ACPI_TYPE_PACKAGE 4
#define ACPI_TYPE_DEVICE 6
#define ACPI_ALLOCATE_BUFFER ((size_t)-1)
union acpi_object { int type; struct { int type; unsigned long long value; } integer; };
struct acpi_buffer { size_t length; void *pointer; };
struct acpi_object_list { unsigned int count; union acpi_object *pointer; };
typedef struct nv_state_t nv_state_t;
typedef struct { int dev; } nv_linux_state_t;
static nv_linux_state_t g_nvl;
static int g_gpuNode;
#define NV_API_CALL
#define NV_DBG_ERRORS 0
#define NV_DBG_INFO 0
#define nv_printf(level, ...) ((void)0)
#define NV_MAY_SLEEP() 1
#define NV_GET_NVL_FROM_NV_STATE(nv) (&g_nvl)
#define ACPI_HANDLE(dev) (GPU_HAS_ACPI_HANDLE ? (acpi_handle)&g_gpuNode : NULL)
#define NV_GET_NV_STATE(pGpu) ((nv_state_t *)(pGpu))
#define kfree free

static acpi_status acpi_get_next_object(int type, acpi_handle parent, acpi_handle child, acpi_handle *next)
{
    (void)type;
    if (parent != (acpi_handle)&g_gpuNode)
        return AE_NOT_FOUND;
    unsigned i = 0;
    if (child != NULL)
        i = (unsigned)((const CHILD *)child - CHILDREN) + 1;
    if (i >= N_CHILD)
        return AE_NOT_FOUND;
    *next = (acpi_handle)&CHILDREN[i];
    return AE_OK;
}
static acpi_status acpi_evaluate_integer(acpi_handle h, const char *name, void *args, unsigned long long *v)
{
    const CHILD *c = h;
    (void)args;
    if (strcmp(name, "_ADR") != 0 || !c->hasAdr)
        return AE_NOT_FOUND;
    *v = c->adr;
    return AE_OK;
}
static acpi_status acpi_evaluate_object(acpi_handle h, acpi_string name, struct acpi_object_list *in,
                                        struct acpi_buffer *out)
{
    const CHILD *c = h;
    const METHOD *m = strcmp(name, "MXDM") == 0 ? &c->mxdm : strcmp(name, "MXDS") == 0 ? &c->mxds : NULL;
    (void)in;
    if (m == NULL || !m->present)
        return AE_NOT_FOUND;
    union acpi_object *o = calloc(1, sizeof(*o));
    o->type = m->isInteger ? ACPI_TYPE_INTEGER : ACPI_TYPE_PACKAGE;
    o->integer.value = m->value;
    out->pointer = o;
    return AE_OK;
}

/* ---- RM side of ACPI, outside the code under test ---- */
static void gpuSetGC6SBIOSCapabilities(OBJGPU *pGpu) { (void)pGpu; }
static NV_STATUS osCallACPI_DOD(OBJGPU *pGpu, NvU32 *pOut, NvU32 *pSize)
{
    (void)pGpu;
    if (DOD_STATUS != NV_OK)
        return DOD_STATUS;
    for (unsigned i = 0; i < DOD_N; i++)
        pOut[i] = DOD_IDS[i];
    *pSize = DOD_N * sizeof(NvU32);
    return NV_OK;
}
static NV_STATUS osCallACPI_DSM(OBJGPU *pGpu, ACPI_DSM_FUNCTION f, NvU32 sub, NvU32 *pInOut, NvU16 *pSize)
{
    (void)pGpu; (void)pSize;
    if (f == ACPI_DSM_FUNCTION_JT && sub == JT_FUNC_CAPS) { *pInOut = JT_CAPS; return JT_STATUS; }
    if (f == ACPI_DSM_FUNCTION_NVOP && sub == NVOP_FUNC_OPTIMUSCAPS) { *pInOut = NVOP_CAPS; return NVOP_STATUS; }
    return NV_ERR_NOT_SUPPORTED;
}

#include "excerpt.h"

static void bus(const char *tag, const BUSINFO *b)
{
    printf("%s vendor=0x%04x device=0x%04x subvendor=0x%04x subdevice=0x%04x revision=0x%02x packed=0x%016llx\n",
           tag, b->vendorID, b->deviceID, b->subvendorID, b->subdeviceID, b->revisionID,
           (unsigned long long)b->deviceID | (unsigned long long)b->vendorID << 16 |
           (unsigned long long)b->subdeviceID << 32 | (unsigned long long)b->subvendorID << 48);
}

int main(void)
{
    static OBJCL cl;
    static GPUARCH_STUB arch;
    static OBJGPU gpu = { &arch };

    NV_STATUS st = clStoreBusTopologyCache_IMPL(&gpu, &cl, GPU_DOMAIN, PCI_MAX_BUSES, NV_FALSE);
    unsigned n = 0, hosts = 0, matches = 0;
    for (PBUSTOPOLOGYINFO p = cl.pBusTopologyInfo; p; p = p->next)
    {
        n++;
        hosts += p->pciSubBaseClass == PCI_COMMON_CLASS_SUBBASECLASS_HOST;
        for (unsigned i = 0; chipsetInfo[i].vendorID; i++)
            if (p->busInfo.vendorID == chipsetInfo[i].vendorID && p->busInfo.deviceID == chipsetInfo[i].deviceID)
            {
                matches++;
                printf("TABLE_MATCH index=%u %04x:%04x class=0x%04x at %02x:%02x.%x name=%s\n", i,
                       p->busInfo.vendorID, p->busInfo.deviceID, p->pciSubBaseClass, p->bus, p->device, p->func,
                       chipsetInfo[i].name);
            }
    }
    printf("TOPOLOGY status=0x%x functions=%u host_bridges=%u table_matches=%u\n", st, n, hosts, matches);

    NvU16 index = 0;
    st = clFindFHBAndGetChipsetInfoIndex_IMPL(&cl, &index);
    if (st == NV_OK)
    {
        cl.Chipset = chipsetInfo[index].chipset;
        if (chipsetInfo[index].setupFunc != NULL)
            chipsetInfo[index].setupFunc(&cl);
    }
    printf("FIND status=0x%x index=%u name=%s chipset=0x%x setup=%s\n", st, index, chipsetInfo[index].name,
           cl.Chipset, g_setup ? g_setup : "none");
    printf("FHB at %04x:%02x:%02x.%x\n", cl.FHBAddr.domain, cl.FHBAddr.bus, cl.FHBAddr.device, cl.FHBAddr.func);
    bus("FHB_BUSINFO", &cl.FHBBusInfo);
    printf("CHIPSETID at %04x:%02x:%02x.%x\n", cl.chipsetIDBusAddr.domain, cl.chipsetIDBusAddr.bus,
           cl.chipsetIDBusAddr.device, cl.chipsetIDBusAddr.func);
    bus("CHIPSET_BUSINFO", &cl.chipsetIDInfo);

    _acpiCacheMethodData(&gpu);
    const ACPI_METHOD_DATA *a = &gpu.acpiMethodData;
    printf("ACPI bValid=%u dod.status=0x%x dod.len=%u\n", a->bValid, a->dodMethodData.status,
           a->dodMethodData.acpiIdListLen);
    printf("MUX tableLen=%u\n", a->muxMethodData.tableLen);
    for (NvU32 i = 0; i < a->muxMethodData.tableLen; i++)
    {
        const MUX_METHOD_DATA_ELEMENT *t[3] = {&a->muxMethodData.acpiIdMuxModeTable[i],
                                               &a->muxMethodData.acpiIdMuxPartTable[i],
                                               &a->muxMethodData.acpiIdMuxStateTable[i]};
        static const char *names[3] = {"MODE", "PART", "STATE"};
        for (int k = 0; k < 3; k++)
            printf("MUX_%s[%u] acpiId=0x%08x mode=0x%x status=0x%x\n", names[k], i, t[k]->acpiId, t[k]->mode,
                   t[k]->status);
    }
    return 0;
}
"""


def capture_pci(domain: int) -> list[tuple[int, int, int, int, bytes]]:
    out = []
    for d in sorted(PCI.iterdir()):
        m = re.fullmatch(r"([0-9a-f]{4}):([0-9a-f]{2}):([0-9a-f]{2})\.([0-7])", d.name)
        if not m:
            continue
        dom, b, s, f = (int(x, 16) for x in m.groups())
        if dom == domain:
            out.append((dom, b, s, f, (d / "config").read_bytes()))
    return sorted(out, key=lambda t: t[:4])


def gpu_bdf() -> str:
    for d in sorted(PCI.iterdir()):
        if (d / "vendor").read_text().strip() == "0x10de" and (d / "class").read_text().startswith("0x03"):
            return d.name
    raise SystemExit("no NVIDIA display device found")


def sysfs_children(bdf: str) -> tuple[bool, list[str]]:
    """The GPU's ACPI companion and the _ADR of each child device Linux enumerated under it. Linux skips devices
    whose _STA says absent, so this can miss children the namespace walk in nv_acpi_mux_method would still see."""
    fw = PCI / bdf / "firmware_node"
    if not fw.exists():
        return False, []
    kids = []
    for c in sorted(fw.resolve().iterdir()):
        if c.is_dir() and (c / "path").exists():
            adr = c / "adr"
            kids.append(adr.read_text().strip() if adr.exists() else "noadr")
    return True, kids


def parse_child(spec: str) -> tuple[int, int, tuple, tuple]:
    parts = spec.split(":")
    has, adr = (0, 0) if parts[0] == "noadr" else (1, int(parts[0], 0))
    meth = {"MXDM": (0, 0, 0), "MXDS": (0, 0, 0)}
    for p in parts[1:]:
        k, v = p.split("=")
        meth[k] = (1, 0, 0) if v == "nonint" else (1, 1, int(v, 0))
    return has, adr, meth["MXDM"], meth["MXDS"]


def inputs_h(domain, devs, has_handle, dod_status, dod, jt, nvop, children) -> str:
    lines = [f"#define GPU_DOMAIN {domain}u", f"#define GPU_HAS_ACPI_HANDLE {int(has_handle)}"]
    for i, (_, _, _, _, cfg) in enumerate(devs):
        lines.append(f"static const NvU8 CFG_{i}[] = {{{', '.join(str(b) for b in cfg)}}};")
    lines.append("static const DEV DEVS[] = {")
    for i, (dom, b, s, f, cfg) in enumerate(devs):
        lines.append(f"    {{{dom}u, {b}, {s}, {f}, {len(cfg)}u, CFG_{i}}},")
    lines += ["};", f"#define N_DEVS {len(devs)}u",
              f"#define DOD_STATUS 0x{dod_status:x}u", f"#define DOD_N {len(dod)}u",
              f"static const NvU32 DOD_IDS[] = {{{', '.join(hex(x) for x in dod) or '0'}}};",
              f"#define JT_STATUS 0x{jt[0]:x}u", f"#define JT_CAPS 0x{jt[1]:x}u",
              f"#define NVOP_STATUS 0x{nvop[0]:x}u", f"#define NVOP_CAPS 0x{nvop[1]:x}u",
              "typedef struct { int present, isInteger; unsigned long long value; } METHOD;",
              "typedef struct { int hasAdr; unsigned long long adr; METHOD mxdm, mxds; } CHILD;",
              "static const CHILD CHILDREN[] = {"]
    for has, adr, mxdm, mxds in children:
        lines.append(f"    {{{has}, 0x{adr:x}ull, {{{mxdm[0]}, {mxdm[1]}, {mxdm[2]}ull}}, "
                     f"{{{mxds[0]}, {mxds[1]}, {mxds[2]}ull}}}},")
    if not children:
        lines.append("    {0, 0, {0, 0, 0}, {0, 0, 0}},")
    lines += ["};", f"#define N_CHILD {len(children)}u"]
    return "\n".join(lines) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--root", type=Path, default=Path(os.environ.get("NV_OGKM_620", DEFAULT_REF)))
    ap.add_argument("--bdf", default=None, help="GPU (default: the first NVIDIA display device)")
    ap.add_argument("--dod", nargs="*", default=None, help="the GPU node's _DOD IDs, as stock reads them")
    ap.add_argument("--dod-status", type=lambda x: int(x, 0), default=0)
    ap.add_argument("--child", action="append", default=None,
                    help="child Device of the GPU node: ADR|noadr[:MXDM=v|nonint][:MXDS=v|nonint]; "
                         "default: the children Linux enumerated in sysfs, with no MXDM/MXDS")
    ap.add_argument("--jt", nargs=2, type=lambda x: int(x, 0), default=[0, 0], metavar=("STATUS", "CAPS"))
    ap.add_argument("--nvop", nargs=2, type=lambda x: int(x, 0), default=[0, 0], metavar=("STATUS", "CAPS"))
    args = ap.parse_args()

    bdf = args.bdf or gpu_bdf()
    domain = int(bdf.split(":")[0], 16)
    devs = capture_pci(domain)
    has_handle, kids = sysfs_children(bdf)
    if args.child is None:
        children = [parse_child(k) for k in kids]
    else:
        children = [parse_child(c) for c in args.child]
    dod = [int(x, 0) for x in (args.dod or [])]
    print(f"INPUT gpu={bdf} acpi_handle={int(has_handle)} sysfs_children={kids or 'none'} "
          f"config_bytes={sorted({len(d[4]) for d in devs})} dod={[hex(x) for x in dod]} "
          f"children={[(hex(c[1]) if c[0] else 'noadr') for c in children]}")

    with tempfile.TemporaryDirectory() as tmp:
        t = Path(tmp)
        (t / "excerpt.h").write_text(excerpts(args.root))
        (t / "inputs.h").write_text(inputs_h(domain, devs, has_handle, args.dod_status, dod, args.jt, args.nvop,
                                             children))
        (t / "harness.c").write_text(HARNESS)
        exe = t / "platform"
        cmd = ["cc", "-std=gnu11", "-O1", "-w", "-DNVCPU_X86_64=1", "-DNV_UNIX=1", "-DNV_LINUX=1", "-I", str(t)]
        for d in INCLUDE_DIRS + ("src/common/shared/inc",):
            cmd += ["-I", str(args.root / d)]
        subprocess.run(cmd + ["-o", str(exe), str(t / "harness.c")], check=True)
        r = subprocess.run([str(exe)], capture_output=True, text=True)
        print(r.stdout, end="")
        return r.returncode


if __name__ == "__main__":
    sys.exit(main())
