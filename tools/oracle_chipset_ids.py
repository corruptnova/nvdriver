#!/usr/bin/env python3
"""Chipset IDs and ACPI MUX rows that stock CPU-RM sends GSP-RM: NVIDIA's code, compiled verbatim, over fixed inputs.

From each open-gpu-kernel-modules checkout (580.178.04 and 620.73.04) this compiles, unchanged:

  chipset   clStoreBusTopologyCache_IMPL (chipset_pcie.c, the scan clInitPcie runs; 620 is run with the
            bug-5395859 DFS scan off, as on every chip but GB20B/GB20C), clFindFHBAndGetChipsetInfoIndex_IMPL and
            getSubsystemFromPCIECapabilities (chipset.c), and chipsetInfo[] (nvcst.h; setup functions are stubs)
  ACPI MUX  _acpiCacheMethodData (acpi_common.c), osCallACPI_MXDM/MXDS (os.c), osCallACPI_MXID (os_stubs.c) and
            nv_acpi_mux_method (kernel-open/nvidia/nv-acpi.c), over a model of the GPU's ACPI node

and runs them over the PCI functions and ACPI nodes defined in cases() below. clInitPcie's use of the result
(Chipset = chipsetInfo[index].chipset when the search returns NV_OK) is reproduced in the harness.

It writes two files:

  src/nvidia/src/gpu/chipset_info_generated.rs  chipsetInfo[] (vendor, device, chipset) of both versions
  src/nvidia/src/gpu/chipset_ids_vectors.rs     the cases and NVIDIA's results; chipset_ids_tests.rs replays them

  python3 tools/oracle_chipset_ids.py [--root-580 DIR] [--root-620 DIR] [--check]

Exit 2 = skipped (no checkout); the committed files still run in cargo test.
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
from oracle_ga10x_gsp620_init import INCLUDE_DIRS, excerpt, macros  # noqa: E402

REFS = {
    580: ("580.178.04", "NV_OGKM_580", ROOT / "target/ref-ogkm/580.178.04"),
    620: ("620.73.04", "NV_OGKM_620", ROOT / "target/ref-ogkm/620.73.04"),
}
OUT_TABLE = ROOT / "src/nvidia/src/gpu/chipset_info_generated.rs"
OUT_VECTORS = ROOT / "src/nvidia/src/gpu/chipset_ids_vectors.rs"


def func(text: str, start: str) -> str:
    """A whole top-level function: from its signature to the first closing brace in column 0."""
    return excerpt(text, start, "\n}\n")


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

    # NBADDR moved from g_gpu_nvoc.h (580) to nvpcie.h (620, which the harness includes)
    gpu_nvoc = (gen / "g_gpu_nvoc.h").read_text()
    nbaddr = excerpt(gpu_nvoc, "typedef struct NBADDR\n{", "} NBADDR;") if "typedef struct NBADDR\n{" in gpu_nvoc else ""
    table = excerpt(nvcst, "#define CHIPSET_SETUP_FUNC(name)", '"Unknown",      NULL}\n};')
    setups = sorted(set(re.findall(r"^CHIPSET_SETUP_FUNC\((\w+)\)", table, re.M)))
    setup_bodies = "\n".join(f"static NV_STATUS {n}(OBJCL *pCl) {{ (void)pCl; return NV_OK; }}" for n in setups)
    return "\n".join([
        "/* g_gpu_nvoc.h (580 only), verbatim */",
        nbaddr,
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
        "/* nvcst.h, verbatim (setup-function prototypes and chipsetInfo[]) */",
        table,
        setup_bodies,
        "/* chipset.c and chipset_pcie.c, verbatim */",
        func(chipset, "static void getSubsystemFromPCIECapabilities"),
        func(chipset, "NV_STATUS\nclFindFHBAndGetChipsetInfoIndex_IMPL"),
        func(pcie, "NV_STATUS\nclStoreBusTopologyCache_IMPL\n("),
        "/* nv-acpi.c, os.c, os_stubs.c, acpi_common.c, verbatim */",
        func(nvacpi, "NV_STATUS NV_API_CALL nv_acpi_mux_method(\n"),
        func(osc, "NV_STATUS osCallACPI_MXDS\n("),
        func(osc, "NV_STATUS osCallACPI_MXDM\n("),
        func(stubs, "NV_STATUS osCallACPI_MXID("),
        func(acpi, "static void\n_acpiCacheMethodData\n("),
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

/* ---- PCI functions of the current case ---- */
typedef struct { NvU32 domain; NvU8 bus, dev, fn; const NvU8 *cfg; } DEV;
typedef struct { NvU32 gpuDomain; NvU32 n; const DEV *devs; } PCASE;
typedef struct { int present, isInteger; unsigned long long value; } METHOD;
typedef struct { int hasAdr; unsigned long long adr; METHOD mxdm, mxds; } CHILD;
typedef struct { int hasHandle; NvU32 dodStatus; NvU32 dodN; const NvU32 *dod; NvU32 nChild; const CHILD *child; }
    MCASE;
#include "cases.h"
static const PCASE *g_case;
static const MCASE *g_mcase;

static NvU32 rd(const DEV *d, NvU32 off, NvU32 n)
{
    NvU32 v = 0;
    for (NvU32 i = 0; i < n; i++)
        v |= (NvU32)d->cfg[(off + i) & 0xff] << (8 * i);
    return v;
}
void *osPciInitHandle(NvU32 domain, NvU8 bus, NvU8 slot, NvU8 function, NvU16 *pVendor, NvU16 *pDevice)
{
    for (unsigned i = 0; i < g_case->n; i++)
    {
        const DEV *d = &g_case->devs[i];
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

/* ---- Linux ACPI: the GPU node of the current MUX case and its child devices ---- */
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
#define ACPI_HANDLE(dev) (g_mcase->hasHandle ? (acpi_handle)&g_gpuNode : NULL)
#define NV_GET_NV_STATE(pGpu) ((nv_state_t *)(pGpu))
#define kfree free

static acpi_status acpi_get_next_object(int type, acpi_handle parent, acpi_handle child, acpi_handle *next)
{
    (void)type;
    if (parent != (acpi_handle)&g_gpuNode)
        return AE_NOT_FOUND;
    unsigned i = 0;
    if (child != NULL)
        i = (unsigned)((const CHILD *)child - g_mcase->child) + 1;
    if (i >= g_mcase->nChild)
        return AE_NOT_FOUND;
    *next = (acpi_handle)&g_mcase->child[i];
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
    if (g_mcase->dodStatus != NV_OK)
        return g_mcase->dodStatus;
    for (unsigned i = 0; i < g_mcase->dodN; i++)
        pOut[i] = g_mcase->dod[i];
    *pSize = g_mcase->dodN * sizeof(NvU32);
    return NV_OK;
}
static NV_STATUS osCallACPI_DSM(OBJGPU *pGpu, ACPI_DSM_FUNCTION f, NvU32 sub, NvU32 *pInOut, NvU16 *pSize)
{
    (void)pGpu; (void)f; (void)sub; (void)pInOut; (void)pSize;
    return NV_ERR_NOT_SUPPORTED;
}

#include "excerpt.h"

static void bus(const char *tag, const BUSINFO *b)
{
    printf(" %s %u %u %u %u %u", tag, b->deviceID, b->vendorID, b->subdeviceID, b->subvendorID, b->revisionID);
}

int main(void)
{
    for (unsigned i = 0;; i++)
    {
        printf("I %u %u %u\n", chipsetInfo[i].vendorID, chipsetInfo[i].deviceID, chipsetInfo[i].chipset);
        if (!chipsetInfo[i].vendorID)
            break;
    }
    for (unsigned c = 0; c < N_PCASES; c++)
    {
        static OBJCL cl;
        static GPUARCH_STUB arch;
        static OBJGPU gpu = { &arch };
        memset(&cl, 0, sizeof(cl));
        g_case = &PCASES[c];
#if RM_VERSION == 580
        NV_STATUS st = clStoreBusTopologyCache_IMPL(&cl, g_case->gpuDomain, PCI_MAX_BUSES);
#else
        NV_STATUS st = clStoreBusTopologyCache_IMPL(&gpu, &cl, g_case->gpuDomain, PCI_MAX_BUSES, NV_FALSE);
#endif
        for (PBUSTOPOLOGYINFO p = cl.pBusTopologyInfo; p; p = p->next)
            printf("T %u %u %u %u %u %u %u %u %u %u %u\n", c, p->domain, p->bus, p->device, p->func,
                   p->pciSubBaseClass, p->busInfo.vendorID, p->busInfo.deviceID, p->busInfo.subvendorID,
                   p->busInfo.subdeviceID, p->busInfo.revisionID);
        NvU16 index = 0xffff;
        NV_STATUS fst = clFindFHBAndGetChipsetInfoIndex_IMPL(&cl, &index);
        if (fst == NV_OK)
            cl.Chipset = chipsetInfo[index].chipset;
        printf("R %u %u %u %u %u", c, st, fst, index, cl.Chipset);
        bus("F", &cl.FHBBusInfo);
        bus("C", &cl.chipsetIDInfo);
        printf("\n");
    }
    for (unsigned c = 0; c < N_MCASES; c++)
    {
        static OBJGPU gpu;
        memset(&gpu, 0, sizeof(gpu));
        g_mcase = &MCASES[c];
        _acpiCacheMethodData(&gpu);
        const MUX_METHOD_DATA *m = &gpu.acpiMethodData.muxMethodData;
        printf("M %u %u", c, m->tableLen);
        for (NvU32 i = 0; i < m->tableLen; i++)
        {
            const MUX_METHOD_DATA_ELEMENT *t[3] = {&m->acpiIdMuxModeTable[i], &m->acpiIdMuxPartTable[i],
                                                   &m->acpiIdMuxStateTable[i]};
            for (int k = 0; k < 3; k++)
                printf(" %u %u %u", t[k]->acpiId, t[k]->mode, t[k]->status);
        }
        printf("\n");
    }
    return 0;
}
"""


# ---- PCI cases ----

def fn(bus, dev, f, vendor, device, cls, *, dom=0, hdr=0, rev=0, subv=0, subd=0, secbus=0, ssvid=None):
    """One PCI function's config space as sparse bytes. `cls` is the class/subclass word at 0x0A; `ssvid`
    = (subvendor, subdevice) puts a PCI Express capability at 0x40 and a Subsystem ID capability (0x0D) after it."""
    cfg = {}

    def put(off, val, n):
        for i in range(n):
            cfg[off + i] = (val >> (8 * i)) & 0xff

    put(0x00, vendor, 2)
    put(0x02, device, 2)
    put(0x08, rev, 1)
    put(0x0a, cls, 2)
    put(0x0e, hdr, 1)
    if hdr & 0x7f == 1:
        put(0x19, secbus, 1)
    put(0x2c, subv, 2)
    put(0x2e, subd, 2)
    if ssvid is not None:
        put(0x06, 0x10, 2)            # status: capabilities list
        put(0x34, 0x40, 1)
        put(0x40, 0x8010, 2)          # PCI Express, next 0x80
        put(0x80, 0x000d, 2)          # Subsystem ID, last
        put(0x84, ssvid[0], 2)
        put(0x86, ssvid[1], 2)
    return (dom, bus, dev, f, {k: v for k, v in cfg.items() if v})


INTEL, NV = 0x8086, 0x10de
Q35 = 0x29c0          # in chipsetInfo[] of both versions (BearlakeB, CS_INTEL_29X0)
GRANTSDALE = 0x2580   # the first entry of both tables
ARROWLAKE = 0x7d06    # only in 620


def laptop():
    return [
        fn(0, 0, 0, INTEL, 0x4637, 0x0600, rev=2, subv=0x103c, subd=0x8bc2),
        fn(0, 1, 0, INTEL, 0x460d, 0x0604, hdr=0x01, rev=2, secbus=1),
        fn(0, 2, 0, INTEL, 0xa7a8, 0x0300, rev=4, subv=0x103c, subd=0x8bc2),
        fn(0, 0x1f, 0, INTEL, 0x7a0c, 0x0601, hdr=0x80, rev=0x11, subv=0x103c, subd=0x8bc2),
        fn(0, 0x1f, 3, INTEL, 0x7a50, 0x0403, rev=0x11, subv=0x103c, subd=0x8bc2),
        fn(0, 0x1f, 5, INTEL, 0x7a24, 0x0c80, rev=0x11, subv=0x103c, subd=0x8bc2),
        fn(1, 0, 0, NV, 0x28a0, 0x0300, hdr=0x80, rev=0xa1, subv=0x103c, subd=0x8bc2),
        fn(1, 0, 1, NV, 0x22be, 0x0403, rev=0xa1, subv=0x103c, subd=0x8bc2),
    ]


def pcases():
    """(name, gpu domain, functions)."""
    gpu = fn(1, 0, 0, NV, 0x2684, 0x0300, hdr=0x80, rev=0xa1, subv=0x1043, subd=0x88e2)
    rp = fn(0, 1, 0, INTEL, 0x460d, 0x0604, hdr=0x01, secbus=1)
    return [
        ("laptop: no table entry, first host bridge", 0, laptop()),
        ("q35 host bridge in the table", 0, [
            fn(0, 0, 0, INTEL, Q35, 0x0600, subv=0x1af4, subd=0x1100),
            fn(0, 1, 0, 0x1b36, 0x000c, 0x0604, hdr=0x01, secbus=1, ssvid=(0x1b36, 0)),
            gpu]),
        ("table entry on a root port, subsystem from its capability", 0, [
            fn(0, 0, 0, INTEL, 0x4637, 0x0600, rev=2, subv=0x103c, subd=0x8bc2),
            fn(0, 1, 0, INTEL, Q35, 0x0604, hdr=0x01, rev=3, secbus=1, ssvid=(0x1028, 0x0abc)),
            gpu]),
        ("table entry on a root port, subsystem in the header", 0, [
            fn(0, 0, 0, INTEL, 0x4637, 0x0600, rev=2, subv=0x103c, subd=0x8bc2),
            fn(0, 1, 0, INTEL, Q35, 0x0604, hdr=0x01, rev=3, secbus=1, subv=0x17aa, subd=0x22c1,
               ssvid=(0x1028, 0x0abc)),
            gpu]),
        ("table ID on a USB controller (bridge class only in 620)", 0, [
            fn(0, 0, 0, INTEL, 0x4637, 0x0600, rev=2, subv=0x103c, subd=0x8bc2),
            fn(0, 0x14, 0, INTEL, Q35, 0x0c03, rev=1, ssvid=(0x1028, 0x0abc)),
            rp, gpu]),
        ("table ID on a display controller (subclass 0: FHB in 580)", 0, [
            fn(0, 0, 0, INTEL, 0x4637, 0x0600, rev=2, subv=0x103c, subd=0x8bc2),
            fn(0, 2, 0, INTEL, GRANTSDALE, 0x0300, rev=7, subv=0x103c, subd=0x8bc2),
            rp, gpu]),
        ("table entry at bus 0x40, device 0, function 0", 0, [
            fn(0, 0, 0, INTEL, 0x4637, 0x0600, rev=2),
            fn(0x40, 0, 0, INTEL, Q35, 0x0604, hdr=0x01, rev=5, secbus=0x41, subv=0x8086, subd=0x0001),
            gpu]),
        ("two table entries: the lower table index wins", 0, [
            fn(0, 0, 0, INTEL, Q35, 0x0600, rev=1, subv=0x1af4, subd=0x1100),
            fn(0, 1, 0, INTEL, GRANTSDALE, 0x0600, rev=2, subv=0x1af4, subd=0x1101),
            gpu]),
        ("620-only table entry", 0, [
            fn(0, 0, 0, INTEL, ARROWLAKE, 0x0600, rev=1, subv=0x1043, subd=0x88e2),
            rp, gpu]),
        ("no host bridge: first P2P bridge, subsystem from its capability", 0, [
            fn(0, 2, 0, INTEL, 0xa7a8, 0x0300),
            fn(0, 6, 0, INTEL, 0x464d, 0x0604, hdr=0x01, secbus=2, ssvid=(0x103c, 0x8bc3)),
            fn(0, 1, 0, INTEL, 0x460d, 0x0604, hdr=0x01, secbus=1, ssvid=(0x103c, 0x8bc2)),
            gpu]),
        ("only a 3D controller", 0, [
            fn(0, 4, 0, NV, 0x20b0, 0x0302, rev=0xa1, subv=0x10de, subd=0x1450)]),
        ("nothing to find in domain 0", 0, [
            fn(0, 2, 0, INTEL, 0xa7a8, 0x0300), fn(0, 0x14, 0, INTEL, 0x7a60, 0x0c03)]),
        ("GPU in domain 1 with no bridge there: host bridge from domain 0", 1, [
            fn(0, 0, 0, INTEL, Q35, 0x0600, rev=9, subv=0x1af4, subd=0x1100),
            fn(0, 1, 0, INTEL, 0x460d, 0x0604, hdr=0x01, secbus=1),
            fn(1, 0, 0, NV, 0x2684, 0x0300, dom=1, rev=0xa1)]),
        ("GPU in domain 1, nothing anywhere", 1, [
            fn(1, 0, 0, NV, 0x2684, 0x0300, dom=1, rev=0xa1)]),
        ("scan rules: single-function devices, missing function 0, invalid vendor, gaps", 0, [
            fn(0, 3, 0, INTEL, 0x1111, 0x0300),
            fn(0, 3, 1, INTEL, 0x4637, 0x0600, rev=1),                 # skipped: function 0 is single-function
            fn(0, 4, 1, INTEL, 0x4638, 0x0600, rev=2),                 # skipped: no function 0
            fn(0, 5, 0, INTEL, 0x2222, 0x0c03, hdr=0x80),
            fn(0, 5, 2, INTEL, 0x4639, 0x0604, hdr=0x01, rev=3),       # kept: function 1 missing, then 2
            fn(0, 6, 0, 0xffff, 0xffff, 0x0600),                       # invalid vendor ends the device
            fn(0, 7, 0, 0x0000, 0x4640, 0x0600),                       # so does vendor 0
            fn(2, 0, 0, INTEL, 0x463a, 0x0600, rev=4),
            gpu]),
    ]


# ---- ACPI MUX cases: (name, has handle, _DOD status, _DOD IDs, children) ----

def child(adr=None, mxdm=None, mxds=None):
    """A child Device of the GPU node. adr None = no _ADR; method value: None absent, "pkg" non-integer."""
    def meth(v):
        return (0, 0, 0) if v is None else (1, 0, 0) if v == "pkg" else (1, 1, v)
    return (0 if adr is None else 1, adr or 0, meth(mxdm), meth(mxds))


def mcases():
    return [
        ("laptop: one _DOD ID, no matching child", 1, 0, [0x80087330], []),
        ("laptop with the Thunderbolt and PEGB children", 1, 0, [0x80087330],
         [child(0x20000), child(0), child(0x10000), child(0x30000), child(0x10000)]),
        ("no _DOD", 1, 0x56, [], []),
        ("_DOD with no IDs", 1, 0, [], [child(0x100, 1, 1)]),
        ("no ACPI node", 0, 0, [0x100, 0x200], []),
        ("matching children: integer, non-integer and absent methods", 1, 0, [0x100, 0x110, 0x200, 0x300],
         [child(None, 7, 7), child(0x100, 3, 0x1_0000_0002), child(0x110, "pkg", 5), child(0x200),
          child(0x100, 9, 9)]),
        ("sixteen IDs", 1, 0, [0x80000100 + i for i in range(16)],
         [child(0x80000100 + i, i, 16 - i) for i in range(0, 16, 3)]),
    ]


def c_cases(pc, mc) -> str:
    lines = []
    for ci, (_, dom, devs) in enumerate(pc):
        for di, (_, _, _, _, cfg) in enumerate(devs):
            body = ", ".join(f"[{o}] = {v}" for o, v in sorted(cfg.items()))
            lines.append(f"static const NvU8 CFG_{ci}_{di}[256] = {{{body}}};")
        lines.append(f"static const DEV DEVS_{ci}[] = {{")
        for di, (d, b, s, f, _) in enumerate(devs):
            lines.append(f"    {{{d}u, {b}, {s}, {f}, CFG_{ci}_{di}}},")
        lines.append("};")
    lines.append("static const PCASE PCASES[] = {")
    for ci, (_, dom, devs) in enumerate(pc):
        lines.append(f"    {{{dom}u, {len(devs)}u, DEVS_{ci}}},")
    lines += ["};", f"#define N_PCASES {len(pc)}u"]
    for ci, (_, _, _, dod, kids) in enumerate(mc):
        lines.append(f"static const NvU32 DOD_{ci}[] = {{{', '.join(hex(x) for x in dod) or '0'}}};")
        lines.append(f"static const CHILD KIDS_{ci}[] = {{")
        for has, adr, mxdm, mxds in kids or [(0, 0, (0, 0, 0), (0, 0, 0))]:
            lines.append(f"    {{{has}, 0x{adr:x}ull, {{{mxdm[0]}, {mxdm[1]}, 0x{mxdm[2]:x}ull}}, "
                         f"{{{mxds[0]}, {mxds[1]}, 0x{mxds[2]:x}ull}}}},")
        lines.append("};")
    lines.append("static const MCASE MCASES[] = {")
    for ci, (_, has, st, dod, kids) in enumerate(mc):
        lines.append(f"    {{{has}, 0x{st:x}u, {len(dod)}u, DOD_{ci}, {len(kids)}u, KIDS_{ci}}},")
    lines += ["};", f"#define N_MCASES {len(mc)}u"]
    return "\n".join(lines) + "\n"


def run(ver: int, ref: Path, pc, mc) -> dict:
    with tempfile.TemporaryDirectory() as tmp:
        t = Path(tmp)
        (t / "excerpt.h").write_text(excerpts(ref))
        (t / "cases.h").write_text(c_cases(pc, mc))
        (t / "harness.c").write_text(HARNESS)
        exe = t / "oracle"
        cmd = ["cc", "-std=gnu11", "-O1", "-w", "-DNVCPU_X86_64=1", "-DNV_UNIX=1", "-DNV_LINUX=1",
               f"-DRM_VERSION={ver}", "-I", str(t)]
        for d in INCLUDE_DIRS + ("src/common/shared/inc",):
            cmd += ["-I", str(ref / d)]
        cmd += ["-o", str(exe), str(t / "harness.c")]
        subprocess.run(cmd, check=True)
        out = subprocess.run([str(exe)], check=True, capture_output=True, text=True).stdout
    res = {"table": [], "topo": {}, "find": {}, "mux": {}}
    for line in out.splitlines():
        k, *w = line.split()
        if k == "I":
            res["table"].append(tuple(int(x) for x in w))
        elif k == "T":
            res["topo"].setdefault(int(w[0]), []).append(tuple(int(x) for x in w[1:]))
        elif k == "R":
            c = int(w[0])
            v = [int(x) for x in w[1:5]]
            f = [int(x) for x in w[6:11]]
            cs = [int(x) for x in w[12:17]]
            res["find"][c] = (v, f, cs)
        elif k == "M":
            res["mux"][int(w[0])] = [int(x) for x in w[1:]]
        else:
            raise SystemExit(f"unexpected oracle output: {line}")
    return res


def render_table(tags, res) -> str:
    r = ["// Generated by tools/oracle_chipset_ids.py; do not edit.",
         f"//! `chipsetInfo[]` (nvcst.h) of open-gpu-kernel-modules {tags[580]} and {tags[620]}: vendor ID, device ID",
         "//! and `chipset`, in table order, ending with the `{0, 0, CS_UNKNOWN}` terminator. The setup functions",
         "//! are not here: what they set (`OBJCL` PDB properties) is not modelled.", ""]
    for ver in (580, 620):
        tab = res[ver]["table"]
        r.append("#[rustfmt::skip]")
        r.append(f"pub const CHIPSET_INFO_{ver}: [(u16, u16, u32); {len(tab)}] = [")
        for v, d, c in tab:
            r.append(f"    ({v:#06x}, {d:#06x}, {c:#x}),")
        r.append("];")
        r.append("")
    return "\n".join(r)


def render_vectors(tags, pc, mc, res) -> str:
    r = ["// Generated by tools/oracle_chipset_ids.py; do not edit.",
         "//! PCI functions and ACPI nodes, and what NVIDIA's code (open-gpu-kernel-modules "
         f"{tags[580]} and {tags[620]},",
         "//! compiled verbatim) made of them. `chipset_ids_tests.rs` replays them.", "",
         "/// A PCI function: domain, bus, device, function, and its non-zero config bytes (offset, value).",
         "pub type Func = (u32, u8, u8, u8, &'static [(u8, u8)]);",
         "/// A topology entry: domain, bus, device, function, class word, vendor, device, subvendor, subdevice,",
         "/// revision.",
         "pub type Topo = (u32, u8, u8, u8, u16, u16, u16, u16, u16, u8);",
         "/// `BUSINFO`: deviceID, vendorID, subdeviceID, subvendorID, revisionID.",
         "pub type Bus = (u16, u16, u16, u16, u8);",
         "",
         "pub struct Result {",
         "    pub topology_status: u32,",
         "    pub topology: &'static [Topo],",
         "    pub find_status: u32,",
         "    /// `*pChipsetInfoIndex` (0xffff where the search left it unset).",
         "    pub index: u16,",
         "    pub chipset: u32,",
         "    pub fhb: Bus,",
         "    pub chipset_id: Bus,",
         "}",
         "",
         "pub struct PciCase {",
         "    pub name: &'static str,",
         "    pub gpu_domain: u32,",
         "    pub funcs: &'static [Func],",
         "    pub r580: Result,",
         "    pub r620: Result,",
         "}",
         "",
         "/// A child Device of the GPU's ACPI node: `_ADR` (None: none), then MXDM and MXDS: None absent,",
         "/// Some(None) a non-integer result, Some(Some(v)) the integer v.",
         "pub type Child = (Option<u64>, Option<Option<u64>>, Option<Option<u64>>);",
         "/// A MUX row: (acpiId, mode, status) of the mode, part and state tables.",
         "pub type MuxRow = [(u32, u32, u32); 3];",
         "",
         "pub struct MuxCase {",
         "    pub name: &'static str,",
         "    pub has_handle: bool,",
         "    pub dod_status: u32,",
         "    pub dod: &'static [u32],",
         "    pub children: &'static [Child],",
         "    pub rows: &'static [MuxRow],",
         "}",
         ""]

    def bus(b):
        return "(" + ", ".join(f"{x:#x}" for x in b) + ")"

    def result(ver, ci):
        v, f, cs = res[ver]["find"][ci]
        topo = res[ver]["topo"].get(ci, [])
        out = [f"        r{ver}: Result {{",
               f"            topology_status: {v[0]:#x},",
               "            topology: &["]
        for d, b, s, fn_, cls, ven, dev, sv, sd, rev in topo:
            out.append(f"                ({d}, {b:#04x}, {s:#04x}, {fn_}, {cls:#06x}, {ven:#06x}, {dev:#06x}, "
                       f"{sv:#06x}, {sd:#06x}, {rev:#04x}),")
        out += ["            ],",
                f"            find_status: {v[1]:#x},",
                f"            index: {v[2]},",
                f"            chipset: {v[3]:#x},",
                f"            fhb: {bus(f)},",
                f"            chipset_id: {bus(cs)},",
                "        },"]
        return out

    r += ["#[rustfmt::skip]", "pub const PCI_CASES: &[PciCase] = &["]
    for ci, (name, dom, devs) in enumerate(pc):
        r += ["    PciCase {", f"        name: {name!r},".replace("'", '"'), f"        gpu_domain: {dom},",
              "        funcs: &["]
        for d, b, s, f, cfg in devs:
            body = ", ".join(f"({o:#04x}, {v:#04x})" for o, v in sorted(cfg.items()))
            r.append(f"            ({d}, {b:#04x}, {s:#04x}, {f}, &[{body}]),")
        r.append("        ],")
        r += result(580, ci)
        r += result(620, ci)
        r.append("    },")
    r += ["];", ""]

    def opt(m):
        present, is_int, val = m
        return "None" if not present else "Some(None)" if not is_int else f"Some(Some({val:#x}))"

    r += ["#[rustfmt::skip]", "pub const MUX_CASES: &[MuxCase] = &["]
    for ci, (name, has, st, dod, kids) in enumerate(mc):
        m = res[620]["mux"][ci]
        n, flat = m[0], m[1:]
        r += ["    MuxCase {", f"        name: {name!r},".replace("'", '"'),
              f"        has_handle: {'true' if has else 'false'},", f"        dod_status: {st:#x},",
              f"        dod: &[{', '.join(f'{x:#x}' for x in dod)}],", "        children: &["]
        for hasadr, adr, mxdm, mxds in kids:
            a = f"Some({adr:#x})" if hasadr else "None"
            r.append(f"            ({a}, {opt(mxdm)}, {opt(mxds)}),")
        r += ["        ],", "        rows: &["]
        for i in range(n):
            t = flat[9 * i:9 * i + 9]
            r.append("            [" + ", ".join(f"({t[3 * k]:#x}, {t[3 * k + 1]:#x}, {t[3 * k + 2]:#x})"
                                                for k in range(3)) + "],")
        r += ["        ],", "    },"]
    r += ["];", ""]
    return "\n".join(r)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--root-580", type=Path, default=Path(os.environ.get(REFS[580][1], REFS[580][2])))
    ap.add_argument("--root-620", type=Path, default=Path(os.environ.get(REFS[620][1], REFS[620][2])))
    ap.add_argument("--check", action="store_true", help="fail if the generated files are out of date")
    args = ap.parse_args()
    roots = {580: args.root_580, 620: args.root_620}
    tags = {}
    for ver, root in roots.items():
        want = REFS[ver][0]
        mk = root / "version.mk"
        if not mk.is_file():
            print(f"SKIP: no open-gpu-kernel-modules {want} checkout at {root} (set {REFS[ver][1]})")
            return 2
        m = re.search(r"NVIDIA_VERSION\s*=\s*(\S+)", mk.read_text())
        if not m or m.group(1) != want:
            print(f"{root}: version {m.group(1) if m else '?'}, expected {want}", file=sys.stderr)
            return 2
        tags[ver] = want
    pc, mc = pcases(), mcases()
    res = {ver: run(ver, roots[ver], pc, mc) for ver in roots}
    if res[580]["mux"] != res[620]["mux"]:
        print("580 and 620 MUX rows differ; the vectors assume they do not", file=sys.stderr)
        return 1
    files = {OUT_TABLE: render_table(tags, res), OUT_VECTORS: render_vectors(tags, pc, mc, res)}
    if args.check:
        stale = [p for p, text in files.items() if not p.exists() or p.read_text() != text]
        for p in stale:
            print(f"{p} is out of date; run tools/oracle_chipset_ids.py", file=sys.stderr)
        if stale:
            return 1
        print(f"{OUT_TABLE.name}, {OUT_VECTORS.name}: up to date ({len(pc)} PCI cases, {len(mc)} MUX cases)")
        return 0
    for p, text in files.items():
        p.write_text(text)
    print(f"wrote {OUT_TABLE} and {OUT_VECTORS} ({len(pc)} PCI cases, {len(mc)} MUX cases)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
