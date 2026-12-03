/*
 * Runs NVIDIA's GSP_INIT static-info decoder (open-gpu-kernel-modules 620.73.04) over NVKV response streams.
 * tools/oracle_ga10x_gsp620_init.py writes, next to this file:
 *
 *   static_types.h      verbatim: EcidManufacturingInfo .. GspStaticConfigInfo (gsp_static_config.h),
 *                       portStringCopy (nvport string_generic.c), and from gpu_engine_type.c the
 *                       _NV_ENGINE_MAPPINGS table, the NV_MAP_* macros, gpuGetRmEngineTypeFromGMCEngineId_IMPL
 *                       and gpuGetRmEngineTypeCapsFromGMCEngineIdMasks_IMPL
 *   static_functions.h  verbatim from kernel_gsp.c: the handler context, _kgspStaticInfoKeyHandler and
 *                       _kgspDecodeGspStaticInfo
 *   static_streams.h    the response streams (STREAM_WORDS[], STREAMS[] = {offset, count})
 *
 * Output per stream: "S <status>", then "F <field index> <value>" for every flattened GspStaticConfigInfo field
 * that is not zero (FIELDS order in the .py), then "E". A final "M <gmc type> <index> <rm type>" table lists
 * every GMC engine ID that maps to an RM engine type.
 */
#include <stdio.h>
#include <string.h>
#include "nvtypes.h"
#include "nvmisc.h"
#include "nvstatus.h"
#include "rmconfig.h"
#include "nvkv/nvkv.h"
#include "utils/nvprintf.h"
#include "ctrl/ctrl0080/ctrl0080gpu.h"
#include "ctrl/ctrl2080/ctrl2080bios.h"
#include "ctrl/ctrl2080/ctrl2080fb.h"
#include "ctrl/ctrl2080/ctrl2080gpu.h"
#include "gpu/gpu_engine_type.h"
#include "gpu/nvbitmask.h"
#include "gmcapi/gmcapi_engine_types.h"
#include "gmcapi/gmcapi_gsp_config.h"
#include "gmcapi/gmcapi_gsp_config_unstable.h"

#define PORT_ASSERT_CHECKED(x) ((void)0)
#define gpuGetRmEngineTypeFromGMCEngineId(id) gpuGetRmEngineTypeFromGMCEngineId_IMPL(id)
#define gpuGetRmEngineTypeCapsFromGMCEngineIdMasks(c, m, s, n) gpuGetRmEngineTypeCapsFromGMCEngineIdMasks_IMPL(c, m, s, n)

typedef struct OBJRPC { int unused; } OBJRPC;
typedef struct OBJGPU { NvU64 vmmuSegmentSize; } OBJGPU;

#include "static_types.h"

static GspStaticConfigInfo g_sci;
static OBJRPC g_rpc;
static NvU64 g_vgx;
static int g_vgxSet;
#define GPU_GET_GSP_STATIC_INFO(pGpu) (&g_sci)
#define GPU_GET_RPC(pGpu) (&g_rpc)
static void rpcSetIpVersion(OBJGPU *pGpu, OBJRPC *pRpc, NvU32 v) { (void)pGpu; (void)pRpc; g_vgx = v; g_vgxSet = 1; }

#include "static_functions.h"
#include "static_streams.h"

static OBJGPU g_gpu;
static unsigned g_field;

static void out(NvU64 v)
{
    if (v != 0)
        printf("F %u %llu\n", g_field, (unsigned long long)v);
    g_field++;
}
static void outBytes(const void *p, unsigned n)
{
    for (unsigned i = 0; i < n; i++)
        out(((const NvU8 *)p)[i]);
}

static void dump(void)
{
    const GspStaticConfigInfo *s = &g_sci;
    g_field = 0;
    outBytes(s->gidInfo.data, sizeof(s->gidInfo.data));
    out(s->SKUInfo.BoardID);
    outBytes(s->SKUInfo.chipSKU, sizeof(s->SKUInfo.chipSKU));
    outBytes(s->SKUInfo.chipSKUMod, sizeof(s->SKUInfo.chipSKUMod));
    out(s->SKUInfo.skuConfigVersion);
    outBytes(s->SKUInfo.project, sizeof(s->SKUInfo.project));
    outBytes(s->SKUInfo.projectSKU, sizeof(s->SKUInfo.projectSKU));
    outBytes(s->SKUInfo.CDP, sizeof(s->SKUInfo.CDP));
    outBytes(s->SKUInfo.projectSKUMod, sizeof(s->SKUInfo.projectSKUMod));
    out(s->SKUInfo.businessCycle);
    out(s->fbRegionInfoParams.numFBRegions);
    for (int i = 0; i < NV2080_CTRL_CMD_FB_GET_FB_REGION_INFO_MAX_ENTRIES; i++)
    {
        const NV2080_CTRL_CMD_FB_GET_FB_REGION_FB_REGION_INFO *r = &s->fbRegionInfoParams.fbRegion[i];
        out(r->base); out(r->limit); out(r->reserved); out(r->performance);
        out(r->supportCompressed); out(r->supportISO); out(r->bProtected); out(r->regionTag);
    }
    out(s->bPdiValid); out(s->pdi);
    out(s->sriovCaps.bar0Size); out(s->sriovCaps.bar1Size); out(s->sriovCaps.bar2Size);
    out(s->sriovMaxGfid);
    for (int i = 0; i < NVGPU_ENGINE_CAPS_MASK_ARRAY_MAX; i++)
        out(s->engineCaps[i]);
    out(s->poisonFuseEnabled); out(s->fb_length);
    outBytes(s->gpuNameString, sizeof(s->gpuNameString));
    outBytes(s->gpuShortNameString, sizeof(s->gpuShortNameString));
    out(s->bIsQuadroGeneric); out(s->bIsQuadroAd); out(s->bIsNvidiaNvs); out(s->bIsVgx); out(s->bGeforceSmb);
    out(s->bIsTitan); out(s->bIsTesla); out(s->bIsMobile); out(s->bIsCmpSku);
    out(s->bIsGc6Rtd3Allowed); out(s->bIsGc8Rtd3Allowed); out(s->bIsGcOffRtd3Allowed); out(s->bIsGcoffLegacyAllowed);
    out(s->bIsMigSupported); out(s->RTD3GC6TotalBoardPower); out(s->RTD3GC6PerstDelay);
    out(s->bar1PdeBase); out(s->bar2PdeBase);
    out(s->bVbiosValid); out(s->vbiosSubVendor); out(s->vbiosSubDevice); out(s->vbiosRevision); out(s->vbiosOemRevision);
    out(s->bPageRetirementSupported); out(s->bSplitVasBetweenServerClientRm); out(s->bClRootportNeedsNosnoopWAR);
    out(s->hInternalClient); out(s->hInternalDevice); out(s->hInternalSubdevice);
    out(s->bSelfHostedMode); out(s->bAtsSupported); out(s->bSysL2CacheCoherentMode); out(s->bIsGpuUefi); out(s->bIsEfiInit);
    out(s->ecidInfo.info[0]); out(s->ecidInfo.info[1]);
    out(s->fwWprLayoutOffset.nonWprHeapOffset); out(s->fwWprLayoutOffset.frtsOffset);
    out(s->bBusResetRequired); out(s->chipSubRev); out(s->emulationRev1);
    out(g_gpu.vmmuSegmentSize);
    out(g_vgxSet); out(g_vgx);
}

int main(void)
{
    for (unsigned n = 0; n < sizeof(STREAMS) / sizeof(STREAMS[0]); n++)
    {
        g_gpu.vmmuSegmentSize = 0;
        g_vgx = 0;
        g_vgxSet = 0;
        NV_STATUS st = _kgspDecodeGspStaticInfo(&g_gpu, (NvU64 *)&STREAM_WORDS[STREAMS[n][0]], STREAMS[n][1]);
        printf("S %u\n", st);
        dump();
        printf("E\n");
    }
    for (NvU32 t = 0; t < 0x20; t++)
        for (NvU32 i = 0; i < 64; i++)
        {
            NvU32 rm = gpuGetRmEngineTypeFromGMCEngineId_IMPL(NVGMC_ENGINE_ID_NUM(t, i));
            if (rm != RM_ENGINE_TYPE_NULL)
                printf("M %u %u %u\n", t, i, rm);
        }
    return 0;
}
