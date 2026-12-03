//! 620.73.04 client layouts of controls whose parameters changed since 580.178.04, carried to GSP-RM
//! 580.178.04 (the GA10x/AD10x path boots that firmware whatever the userspace version is).
//!
//! Source for every layout and value here: NVIDIA's open-gpu-kernel-modules at tags `580.178.04` and
//! `620.73.04` (`src/common/sdk/nvidia/inc/ctrl/ctrl2080/ctrl2080gpu.h`,
//! `src/nvidia/src/kernel/gpu/subdevice/subdevice_ctrl_gpu_kernel.c` and the files named per item).
//!
//! * `NV2080_CTRL_CMD_GPU_GET_NAME_STRING` (0x20800110): 580 is `{ u32 flags; union { u8 ascii[64];
//!   u16 unicode[64]; } }` (132 bytes); 620 dropped the UNICODE variant: `{ u32 flags; struct { u8
//!   ascii[64]; } }` (68 bytes), and its handler ignores the flags (`gpuGetNameString(pGpu, buf)`).
//! * `NV2080_CTRL_CMD_GPU_GET_INFO_V2` (0x20800102): `{ u32 gpuInfoListSize; { u32 index; u32 data; }
//!   gpuInfoList[N] }` with N = `NV2080_CTRL_GPU_INFO_MAX_LIST_SIZE`: 0x46 (564 bytes) in 580, 0x49
//!   (588 bytes) in 620. `getGpuInfos` rejects a list size of 0 or above N, and an index (bits 23:0)
//!   of N or above, with `NV_ERR_INVALID_ARGUMENT`. 620 added indices 0x1c, 0x43, 0x46, 0x47 and 0x48;
//!   GSP-RM 580 does not know them, so they are answered here as 620's kernel side computes them.
//!   Every other index goes to GSP-RM 580 unchanged (bits 30:24 are 580's GROUP_ID and 620's
//!   TYPE/TYPE_SPECIFIC_ID; both forward a nonzero value to the physical RM).
use crate::gpu::ga10x_gsp as fw;

pub const CMD_GPU_GET_NAME_STRING: u32 = 0x2080_0110;
pub const CMD_GPU_GET_INFO_V2: u32 = 0x2080_0102;

pub const NAME_STRING_LEN: usize = 64;
pub const NAME_STRING_620_BYTES: usize = 4 + NAME_STRING_LEN;
pub const NAME_STRING_580_BYTES: usize = 4 + 2 * NAME_STRING_LEN;
/// `NV2080_CTRL_GPU_GET_NAME_STRING_FLAGS_TYPE_ASCII`.
const NAME_FLAGS_ASCII: u32 = 0;

pub const INFO_MAX_620: usize = 0x49;
pub const INFO_MAX_580: usize = 0x46;
pub const INFO_V2_620_BYTES: usize = 4 + 8 * INFO_MAX_620;
pub const INFO_V2_580_BYTES: usize = 4 + 8 * INFO_MAX_580;

const ST_INVALID_ARGUMENT: u32 = 0x1f;

/// `NV2080_CTRL_GPU_INFO_INDEX_*` added in 620.73.04.
pub const INFO_GPU_UPTIME: u32 = 0x1c;
pub const INFO_GPU_FLA_SYSMEM_CAPABILITY: u32 = 0x43;
pub const INFO_CPU_COHERENT_CACHING_GPU_MEMORY_CAPABILITY: u32 = 0x46;
pub const INFO_GPU_COHERENT_CACHING_CPU_MEMORY_CAPABILITY: u32 = 0x47;
pub const INFO_GPU_CXL_DEVICE: u32 = 0x48;

/// `NV2080_CTRL_GPU_INFO_INDEX_INDEX` (23:0).
const fn info_index(word: u32) -> u32 {
    word & 0x00ff_ffff
}

/// 620 GET_NAME_STRING request -> the 580 one GSP-RM takes: ASCII (620's handler always fills ascii).
pub fn name_string_to_580(p620: &[u8], p580: &mut [u8]) -> bool {
    if p620.len() != NAME_STRING_620_BYTES || p580.len() != NAME_STRING_580_BYTES {
        return false;
    }
    fw::zero(p580);
    fw::wr32(p580, 0, NAME_FLAGS_ASCII).is_ok()
}

/// GSP-RM's 580 answer -> the 620 caller's buffer: the 64 ASCII bytes; the caller's flags word is left
/// as it sent it (620's handler does not write it).
pub fn name_string_from_580(p580: &[u8], p620: &mut [u8]) -> bool {
    if p620.len() != NAME_STRING_620_BYTES || p580.len() != NAME_STRING_580_BYTES {
        return false;
    }
    fw::copy(&mut p620[4..], &p580[4..4 + NAME_STRING_LEN]);
    true
}

/// What 620.73.04's kernel side bases its own answers on, for this GPU.
#[derive(Clone, Copy, Default)]
pub struct LocalInfo {
    /// Seconds since GPU init (`gpuStatePreInit` records `gpuInitUptimeValueUs`).
    pub uptime_s: u32,
    /// `nv_pcie_is_cxl()` at probe (`nv->is_cxl_dev`, kernel-open/nvidia/nv-pci.c).
    pub cxl: bool,
}

/// 620's answer for an index GSP-RM 580 does not know; `None` for the indices GSP-RM 580 answers.
///
/// * 0x1c GPU_UPTIME: `(uptime_us - gpuInitUptimeValueUs) / 1_000_000`.
/// * 0x43 GPU_FLA_SYSMEM_CAPABILITY: `memmgrIsFlaSysmemSupported_HAL`, which for every chip other
///   than GB100/GB102/GB110/GB112/GR100/GR102 is `_d69453` = NV_FALSE (g_mem_mgr_nvoc.c/.h): NO.
/// * 0x46 CPU_COHERENT_CACHING_GPU_MEMORY_CAPABILITY: `PDB_PROP_GPU_COHERENT_CPU_MAPPING`, set only
///   by the NVLink/C2C coherent sysmem setup (kern_mem_sys.c), which a PCIe-attached GPU never runs: NO.
/// * 0x47 GPU_COHERENT_CACHING_CPU_MEMORY_CAPABILITY: `pGSCI->bSysL2CacheCoherentMode`, decoded from
///   GSP's MISC_FEATURES key into a static-info struct zeroed first (kernel_gsp.c, portMemSet before
///   nvkvDecode). GSP-RM 580 sends no such key, so 620's kernel side would read NO.
/// * 0x48 GPU_CXL_DEVICE: `osGpuIsCxlDevice` = `nv->is_cxl_dev`.
pub const fn info_local(word: u32, li: &LocalInfo) -> Option<u32> {
    match info_index(word) {
        INFO_GPU_UPTIME => Some(li.uptime_s),
        INFO_GPU_FLA_SYSMEM_CAPABILITY => Some(0),
        INFO_CPU_COHERENT_CACHING_GPU_MEMORY_CAPABILITY => Some(0),
        INFO_GPU_COHERENT_CACHING_CPU_MEMORY_CAPABILITY => Some(0),
        INFO_GPU_CXL_DEVICE => Some(li.cxl as u32),
        _ => None,
    }
}

/// `getGpuInfos`' argument checks for a 620 request: the list size, then each index.
/// Ok(list size) or Err(RM status).
pub fn info_v2_check_620(p620: &[u8]) -> Result<usize, u32> {
    if p620.len() != INFO_V2_620_BYTES {
        return Err(ST_INVALID_ARGUMENT);
    }
    let n = fw::rd32(p620, 0).map_err(|_| ST_INVALID_ARGUMENT)? as usize;
    if n == 0 || n > INFO_MAX_620 {
        return Err(ST_INVALID_ARGUMENT);
    }
    for i in 0..n {
        let word = fw::rd32(p620, 4 + 8 * i).map_err(|_| ST_INVALID_ARGUMENT)?;
        if info_index(word) as usize >= INFO_MAX_620 {
            return Err(ST_INVALID_ARGUMENT);
        }
    }
    Ok(n)
}

/// Fills in the local answers of a checked 620 request (the data words of 620-only indices).
/// Returns how many entries remain for GSP-RM.
pub fn info_v2_answer_local(p620: &mut [u8], n: usize, li: &LocalInfo) -> usize {
    let mut remote = 0;
    for i in 0..n {
        let word = fw::rd32(p620, 4 + 8 * i).unwrap_or(0);
        match info_local(word, li) {
            Some(v) => {
                let _ = fw::wr32(p620, 8 + 8 * i, v);
            }
            None => remote += 1,
        }
    }
    remote
}

/// The next 580 request: up to `INFO_MAX_580` of the entries GSP-RM answers, starting after the
/// first `skip` of them (a 620 list can hold more than one 580 request takes). Returns how many.
pub fn info_v2_to_580(
    p620: &[u8],
    n: usize,
    li: &LocalInfo,
    skip: usize,
    p580: &mut [u8],
) -> usize {
    if p580.len() != INFO_V2_580_BYTES {
        return 0;
    }
    fw::zero(p580);
    let (mut seen, mut out) = (0usize, 0usize);
    for i in 0..n {
        if out == INFO_MAX_580 {
            break;
        }
        let word = fw::rd32(p620, 4 + 8 * i).unwrap_or(0);
        if info_local(word, li).is_some() {
            continue;
        }
        if seen >= skip {
            let _ = fw::wr32(p580, 4 + 8 * out, word);
            out += 1;
        }
        seen += 1;
    }
    let _ = fw::wr32(p580, 0, out as u32);
    out
}

/// GSP-RM's 580 answer for the request `info_v2_to_580` built with the same `skip` -> the data words
/// of those entries in the 620 caller's list.
pub fn info_v2_from_580(p580: &[u8], p620: &mut [u8], n: usize, li: &LocalInfo, skip: usize) {
    let count = fw::rd32(p580, 0).unwrap_or(0) as usize;
    let (mut seen, mut got) = (0usize, 0usize);
    for i in 0..n {
        if got == count {
            break;
        }
        let word = fw::rd32(p620, 4 + 8 * i).unwrap_or(0);
        if info_local(word, li).is_some() {
            continue;
        }
        if seen >= skip {
            let v = fw::rd32(p580, 8 + 8 * got).unwrap_or(0);
            let _ = fw::wr32(p620, 8 + 8 * i, v);
            got += 1;
        }
        seen += 1;
    }
}
