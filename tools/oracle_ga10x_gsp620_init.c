/*
 * Runs NVIDIA's GSP_INIT system-info encoder against a stand-in GPU state. tools/oracle_ga10x_gsp620_init.py
 * writes two files next to this one before compiling it:
 *
 *   kgsp_excerpt.h   verbatim text from open-gpu-kernel-modules 620.73.04: the OOR_ARCH enum and the default
 *                    timeout macros (generated/g_gpu_nvoc.h), BUSINFO (g_chipset_nvoc.h), PACKED_REGISTRY_*
 *                    (g_os_nvoc.h), gmcapiOorArchRmToGmcapi (gsp_static_config.h)
 *   kgsp_functions.h verbatim from src/kernel/gpu/gsp/kernel_gsp.c: _kgspEncodePackedRegistryKeys and
 *                    _kgspEncodeSystemInfo
 *   scenarios.h      the scenario table (struct Scn, SCN[], N_SCN), generated from the same field list as the
 *                    Rust vectors
 *
 * Everything those functions read from RM state comes from the stand-ins below, filled from one Scn. Output, one
 * line per scenario:
 *   R <status> <outCount> <nwords> <w0> ...   the return value, *pOutCount and the buffer (kvLimit words,
 *                                             prefilled with FILL)
 */
#include <stdio.h>
#include <string.h>
#include "nvtypes.h"
#include "nvmisc.h"
#include "nvstatus.h"
#include "rmconfig.h"
#include "nvBldVer.h"
#include "nvVer.h"
#include "utils/nv_enum.h"
#include "gpu/gpu_acpi_data.h"
#include "nvkv/nvkv.h"
#include "gmcapi/gmcapi_system_info.h"
#include "gmcapi/gmcapi_system_info_unstable.h"
#include "utils/nvprintf.h"
#include "kgsp_excerpt.h"

/* NVOC's getProperty(obj, prop) macro (nvoc/prelude.h) reads generated members; the stand-ins below hold a
 * plain function pointer instead. */
#undef getProperty

#define FILL 0xA5A5A5A5A5A5A5A5ULL
#define MAX_WORDS 8192u

/* ---- stand-in RM objects: only the members the two functions read ---- */

typedef struct PROPS { NvU64 props; NvBool (*getProperty)(void *self, int prop); } PROPS;
static NvBool propGet(void *self, int prop) { return (((PROPS *)self)->props >> prop) & 1; }

enum {
    PDB_PROP_GPU_BEHIND_BRIDGE, PDB_PROP_GPU_UPSTREAM_PORT_L0S_UNSUPPORTED, PDB_PROP_GPU_UPSTREAM_PORT_L1_UNSUPPORTED,
    PDB_PROP_GPU_UPSTREAM_PORT_L1_POR_SUPPORTED, PDB_PROP_GPU_UPSTREAM_PORT_L1_POR_MOBILE_ONLY,
    PDB_PROP_GPU_PRIMARY_DEVICE, PDB_PROP_GPU_UNIX_HDMI_FRL_COMPLIANCE_ENABLED, PDB_PROP_GPU_SUPPORTS_TDR_EVENT,
    PDB_PROP_KBIF_FLR_SUPPORTED, PDB_PROP_KBIF_64BIT_BAR0_SUPPORTED, PDB_PROP_SYS_SUPPORTS_S0IX,
    PDB_PROP_KDISP_FEATURE_STRETCH_VBLANK_CAPABLE, PDB_PROP_KDISP_WINDOW_CHANNEL_ALWAYS_MAPPED,
};

typedef struct MEMORY_DESCRIPTOR { NvU64 addr; } MEMORY_DESCRIPTOR;
#define AT_GPU 1
static NvU64 memdescGetPhysAddr(MEMORY_DESCRIPTOR *m, int at, NvU64 off) { (void)at; return m->addr + off; }

typedef struct OBJGPU {
    NvU64 props;
    NvBool (*getProperty)(void *self, int prop);
    struct { NvU32 PCIDeviceID, PCISubDeviceID, PCIRevisionID; } idInfo;
    struct { NvU64 gpuPhysAddr, gpuPhysFbAddr, gpuPhysInstAddr, gpuPhysIoAddr, nvDomainBusDeviceFunc; OOR_ARCH oorArch; } busInfo;
    ACPI_METHOD_DATA acpiMethodData;
    NvU16 virtualConfigBits;
    struct { NvU32 totalVFs, firstVFOffset; NvU64 firstVFBarAddress[3]; NvBool b64bitVFBar0, b64bitVFBar1, b64bitVFBar2; } sriovState;
    struct { struct { struct { NvBool valid; } addr; } upstreamPort; } gpuClData;
    NvBool bSystemHasMux, bIsPassthru;
} OBJGPU;

typedef struct KernelBif {
    NvU64 props;
    NvBool (*getProperty)(void *self, int prop);
    NvBool bMnocAvailable;
    struct { NvBool bPciePowerControlPresent; NvU32 pciePowerControlValue; } pciePowerControlInfo;
    NvU32 chipsetL1ssEnable, pf0DeviceControl2Reg;
    struct { NvU32 linkCap; } pcieConfigReg;
    NvU64 osPcieAtomicsOpMask;
    NvU32 pcieAtomicsCplDeviceCapMask;
    NV_STATUS mirrorStatus; NvU32 mirrorBase, mirrorSize;   /* what the HAL returns */
} KernelBif;

typedef struct KernelGsp {
    MEMORY_DESCRIPTOR *pMemDesc_simAccessBuf, *pNotifyOpSurfMemDesc;
    PACKED_REGISTRY_TABLE *pRegTable;
} KernelGsp;

typedef struct OBJSYS { NvU64 props; NvBool (*getProperty)(void *, int); NvBool bEnableDynamicGranularityPageArrays; } OBJSYS;
typedef struct OBJHYPERVISOR { NvU32 type; } OBJHYPERVISOR;
typedef struct OBJCL { NvU64 pdb; NvU32 chipsetId; BUSINFO fhb, chipset; } OBJCL;
typedef struct MemoryManager { struct { NvU64 ReservedConsoleDispMemSize; } Ram; NvBool bReserveZeroFbAddressAsRegion; } MemoryManager;
typedef struct KernelMemorySystem { NvBool bPreserveComptagBackingStoreOnSuspend; } KernelMemorySystem;
typedef struct KernelDisplay { NvU64 props; NvBool (*getProperty)(void *, int); } KernelDisplay;
typedef struct KernelFsp { NvBool bClockBoostSupported; } KernelFsp;
typedef struct OBJTMR { NvU64 sysTimerOffsetNs; } OBJTMR;

static OBJSYS g_sys;
static OBJHYPERVISOR g_hyp;
static OBJCL g_clObj, *g_cl;
static KernelBif g_bifObj, *g_bif;
static KernelDisplay g_dispObj, *g_disp;
static KernelFsp g_fspObj, *g_fsp;
static MemoryManager g_mm;
static KernelMemorySystem g_kms;
static OBJTMR g_tmr;
static NvBool g_sim, g_gridSupported, g_cxl, g_tdisp;
static NvU64 g_maxUserVa, g_pageSize;
static NvU32 g_gridCsp;

#define SYS_GET_INSTANCE() (&g_sys)
#define SYS_GET_CL(pSys) (g_cl)
#define SYS_GET_HYPERVISOR(pSys) (&g_hyp)
#define hypervisorGetHypervisorType(pHyp) ((pHyp)->type)
#define GPU_GET_KERNEL_BIF(pGpu) (g_bif)
#define GPU_GET_MEMORY_MANAGER(pGpu) (&g_mm)
#define GPU_GET_KERNEL_MEMORY_SYSTEM(pGpu) (&g_kms)
#define GPU_GET_KERNEL_DISPLAY(pGpu) (g_disp)
#define GPU_GET_KERNEL_FSP(pGpu) (g_fsp)
#define GPU_GET_TIMER(pGpu) (&g_tmr)
#define IS_SIMULATION(pGpu) (g_sim)
static NvU64 osGetMaxUserVa(void) { return g_maxUserVa; }
static NvU64 osGetPageSize(void) { return g_pageSize; }
static NvU32 osGetGridCspSupport(void) { return g_gridCsp; }
static NvBool os_is_grid_supported(void) { return g_gridSupported; }
static NvBool osGpuIsCxlDevice(OBJGPU *pGpu) { (void)pGpu; return g_cxl; }
static NvBool gpuIsTdispFeatureEnabled(OBJGPU *pGpu) { (void)pGpu; return g_tdisp; }

static NV_STATUS kbifGetPciConfigSpacePriMirror_HAL(OBJGPU *pGpu, KernelBif *pBif, NvU32 *pBase, NvU32 *pSize)
{
    (void)pGpu;
    if (pBif->mirrorStatus == NV_OK)
    {
        *pBase = pBif->mirrorBase;
        *pSize = pBif->mirrorSize;
    }
    return pBif->mirrorStatus;
}

static void clSyncWithGsp(OBJCL *pCl, NvU64 *pPdb, NvU32 *pChipsetId, BUSINFO *pFhb, BUSINFO *pChipset)
{
    *pPdb = pCl->pdb;
    *pChipsetId = pCl->chipsetId;
    *pFhb = pCl->fhb;
    *pChipset = pCl->chipset;
}

#include "kgsp_functions.h"

/* ---- scenarios ---- */

#include "scenarios.h"

static OBJGPU g_gpu;
static KernelGsp g_kgsp;
static MEMORY_DESCRIPTOR g_simMd, g_notifyMd;
static NvU64 g_regStore[(sizeof(((Scn *)0)->reg) + 7) / 8];
static NvU64 g_out[MAX_WORDS];

static void busInfo(BUSINFO *b, const NvU64 *v)
{
    b->deviceID = (NvU16)v[0];
    b->vendorID = (NvU16)v[1];
    b->subdeviceID = (NvU16)v[2];
    b->subvendorID = (NvU16)v[3];
    b->revisionID = (NvU8)v[4];
}

static void setup(const Scn *s)
{
    memset(&g_gpu, 0, sizeof(g_gpu));
    g_gpu.getProperty = propGet;
    g_gpu.props = (s->behind_bridge << PDB_PROP_GPU_BEHIND_BRIDGE) |
                  (s->l0s_unsup << PDB_PROP_GPU_UPSTREAM_PORT_L0S_UNSUPPORTED) |
                  (s->l1_unsup << PDB_PROP_GPU_UPSTREAM_PORT_L1_UNSUPPORTED) |
                  (s->l1_por << PDB_PROP_GPU_UPSTREAM_PORT_L1_POR_SUPPORTED) |
                  (s->l1_por_mobile << PDB_PROP_GPU_UPSTREAM_PORT_L1_POR_MOBILE_ONLY) |
                  (s->primary << PDB_PROP_GPU_PRIMARY_DEVICE) |
                  (s->hdmi_frl << PDB_PROP_GPU_UNIX_HDMI_FRL_COMPLIANCE_ENABLED) |
                  (s->tdr << PDB_PROP_GPU_SUPPORTS_TDR_EVENT);
    g_gpu.idInfo.PCIDeviceID = (NvU32)s->dev;
    g_gpu.idInfo.PCISubDeviceID = (NvU32)s->subdev;
    g_gpu.idInfo.PCIRevisionID = (NvU32)s->rev;
    g_gpu.busInfo.gpuPhysAddr = s->phys[0];
    g_gpu.busInfo.gpuPhysFbAddr = s->phys[1];
    g_gpu.busInfo.gpuPhysInstAddr = s->phys[2];
    g_gpu.busInfo.gpuPhysIoAddr = s->phys[3];
    g_gpu.busInfo.nvDomainBusDeviceFunc = s->dbdf;
    g_gpu.busInfo.oorArch = (OOR_ARCH)s->oor_arch;

    ACPI_METHOD_DATA *a = &g_gpu.acpiMethodData;
    a->bValid = (NvBool)s->acpi_valid;
    a->dodMethodData.status = (NV_STATUS)s->dod_status;
    a->dodMethodData.acpiIdListLen = (NvU32)s->dod_len_bytes;
    for (int i = 0; i < 16; i++)
        a->dodMethodData.acpiIdList[i] = (NvU32)s->dod_ids[i];
    a->jtMethodData.status = (NV_STATUS)s->jt_status;
    a->jtMethodData.jtCaps = (NvU32)s->jt_caps;
    a->jtMethodData.jtRevId = (NvU16)s->jt_rev;
    a->jtMethodData.bSBIOSCaps = (NvBool)s->jt_sbios;
    a->muxMethodData.tableLen = (NvU32)s->mux_len;
    for (int i = 0; i < 16; i++)
    {
        MUX_METHOD_DATA_ELEMENT *t[3] = {&a->muxMethodData.acpiIdMuxModeTable[i], &a->muxMethodData.acpiIdMuxPartTable[i],
                                         &a->muxMethodData.acpiIdMuxStateTable[i]};
        for (int k = 0; k < 3; k++)
        {
            t[k]->acpiId = (NvU32)s->mux[i * 9 + k * 3 + 0];
            t[k]->mode = (NvU32)s->mux[i * 9 + k * 3 + 1];
            t[k]->status = (NV_STATUS)s->mux[i * 9 + k * 3 + 2];
        }
    }
    a->capsMethodData.status = (NV_STATUS)s->caps_status;
    a->capsMethodData.optimusCaps = (NvU32)s->optimus_caps;

    g_gpu.virtualConfigBits = (NvU16)s->vcfg;
    g_gpu.sriovState.totalVFs = (NvU32)s->vf_total;
    g_gpu.sriovState.firstVFOffset = (NvU32)s->vf_off;
    for (int i = 0; i < 3; i++)
        g_gpu.sriovState.firstVFBarAddress[i] = s->vf_bar[i];
    g_gpu.sriovState.b64bitVFBar0 = (NvBool)s->vf64[0];
    g_gpu.sriovState.b64bitVFBar1 = (NvBool)s->vf64[1];
    g_gpu.sriovState.b64bitVFBar2 = (NvBool)s->vf64[2];
    g_gpu.gpuClData.upstreamPort.addr.valid = (NvBool)s->upstream_valid;
    g_gpu.bSystemHasMux = (NvBool)s->has_mux;
    g_gpu.bIsPassthru = (NvBool)s->passthru;

    memset(&g_bifObj, 0, sizeof(g_bifObj));
    g_bifObj.getProperty = propGet;
    g_bifObj.props = (s->flr << PDB_PROP_KBIF_FLR_SUPPORTED) | (s->bar0_64b << PDB_PROP_KBIF_64BIT_BAR0_SUPPORTED);
    g_bifObj.bMnocAvailable = (NvBool)s->mnoc;
    g_bifObj.pciePowerControlInfo.bPciePowerControlPresent = (NvBool)s->ppc_present;
    g_bifObj.pciePowerControlInfo.pciePowerControlValue = (NvU32)s->ppc_value;
    g_bifObj.chipsetL1ssEnable = (NvU32)s->l1ss;
    g_bifObj.pf0DeviceControl2Reg = (NvU32)s->devctl2;
    g_bifObj.pcieConfigReg.linkCap = (NvU32)s->linkcap;
    g_bifObj.osPcieAtomicsOpMask = s->atomics_op;
    g_bifObj.pcieAtomicsCplDeviceCapMask = (NvU32)s->atomics_cpl;
    g_bifObj.mirrorStatus = s->mirror_ok ? NV_OK : NV_ERR_NO_SUCH_DOMAIN;
    g_bifObj.mirrorBase = (NvU32)s->mirror_base;
    g_bifObj.mirrorSize = (NvU32)s->mirror_size;
    g_bif = s->has_bif ? &g_bifObj : NULL;

    g_sim = (NvBool)s->sim;
    g_simMd.addr = s->sim_addr;
    g_notifyMd.addr = s->notify_addr;
    g_kgsp.pMemDesc_simAccessBuf = &g_simMd;
    g_kgsp.pNotifyOpSurfMemDesc = s->has_notify ? &g_notifyMd : NULL;
    memcpy(g_regStore, s->reg, sizeof(s->reg));
    g_kgsp.pRegTable = (PACKED_REGISTRY_TABLE *)g_regStore;

    g_mm.Ram.ReservedConsoleDispMemSize = s->console;
    g_mm.bReserveZeroFbAddressAsRegion = (NvBool)s->reserve_zero;
    g_maxUserVa = s->max_user_va;
    g_clObj.pdb = s->cl_props;
    g_clObj.chipsetId = (NvU32)s->chipset_id;
    busInfo(&g_clObj.fhb, s->fhb);
    busInfo(&g_clObj.chipset, s->cs);
    g_cl = s->has_cl ? &g_clObj : NULL;
    g_pageSize = s->page_size;
    g_hyp.type = (NvU32)s->hyp_type;
    g_tmr.sysTimerOffsetNs = s->timer_off;
    g_gridCsp = (NvU32)s->grid_csp;
    g_cxl = (NvBool)s->cxl;
    g_sys.getProperty = propGet;
    g_sys.props = s->s0ix << PDB_PROP_SYS_SUPPORTS_S0IX;
    g_sys.bEnableDynamicGranularityPageArrays = (NvBool)s->dyn_gran;
    g_gridSupported = (NvBool)s->grid_supported;
    g_kms.bPreserveComptagBackingStoreOnSuspend = (NvBool)s->preserve;
    g_tdisp = (NvBool)s->tdisp;
    g_dispObj.getProperty = propGet;
    g_dispObj.props = (s->stretch_vblank << PDB_PROP_KDISP_FEATURE_STRETCH_VBLANK_CAPABLE) |
                      (s->window_mapped << PDB_PROP_KDISP_WINDOW_CHANNEL_ALWAYS_MAPPED);
    g_disp = s->has_disp ? &g_dispObj : NULL;
    g_fspObj.bClockBoostSupported = (NvBool)s->clock_boost;
    g_fsp = s->has_fsp ? &g_fspObj : NULL;
}

int main(void)
{
    for (unsigned n = 0; n < N_SCN; n++)
    {
        const Scn *s = &SCN[n];
        setup(s);
        for (unsigned i = 0; i < MAX_WORDS; i++)
            g_out[i] = FILL;
        NvU32 count = 0xdeadbeef;
        NV_STATUS st = _kgspEncodeSystemInfo(&g_gpu, &g_kgsp, g_out, (NvU32)s->limit, &count);
        printf("R %u %u %u", st, count, MAX_WORDS);
        for (unsigned i = 0; i < MAX_WORDS; i++)
            printf(" %llu", (unsigned long long)g_out[i]);
        printf("\n");
    }
    return 0;
}
