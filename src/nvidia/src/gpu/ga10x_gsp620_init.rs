//! GSP-RM 620.73.04 init handshake: the `GMCAPI_CMD_GSP_INIT` request (reports/r620-gsp-ada/PLAN.md, M2).
//!
//! GSP-RM 620 drops the 580 `GSP_SET_SYSTEM_INFO` / `SET_REGISTRY` RPCs. The kernel driver instead sends one
//! GMCAPI command whose payload is an NVKV stream of system-info keys followed by the registry
//! (`_kgspEncodeSystemInfo` and `_kgspEncodePackedRegistryKeys`, kernel_gsp.c). `encode_system_info` emits the
//! same instructions in the same order. `ga10x_gsp620_init_tests.rs` replays scenarios that
//! `tools/oracle_ga10x_gsp620_init.py` ran through NVIDIA's two functions, compiled verbatim.

use crate::gpu::nvkv::Encoder;

// ---- NVGMC_SI_* keys (gmcapi_system_info.h, gmcapi_system_info_unstable.h) ----

pub const SI_PCI_DEVICE_ID: u64 = 0x0001;
pub const SI_PCI_CONFIG_MIRROR_BASE: u64 = 0x0010;
pub const SI_PCIE_ATOMICS_CPL_DEV_CAP_MASK: u64 = 0x0020;
pub const SI_CHIPSET: u64 = 0x0030;
pub const SI_CHIPSET_L1SS_ENABLE: u64 = 0x0031;
pub const SI_HYPERVISOR_TYPE: u64 = 0x0040;
pub const SI_PCIE_POWER_CONTROL_VALUE: u64 = 0x0050;
pub const SI_GRID_BUILD_CSP: u64 = 0x0060;
pub const SI_HOST_ARCH: u64 = 0x0070;
pub const SI_HOST_OS_TYPE: u64 = 0x0071;
pub const SI_HOST_PAGE_SIZE: u64 = 0x0078;
pub const SI_VF_TOTAL_VFS: u64 = 0x0080;
pub const SI_FHB_BUSINFO_REVISION_ID: u64 = 0x0090;
pub const SI_DEFAULT_TIMEOUT_US_VGPU: u64 = 0x00a0;
pub const SI_ACPI_DOD_STATUS: u64 = 0x0200;
pub const SI_ACPI_DOD_ACPI_IDS: u64 = 0x0210;
pub const SI_ACPI_JT_STATUS: u64 = 0x0220;
pub const SI_ACPI_MUX_TABLE_LEN: u64 = 0x0230;
pub const SI_ACPI_MUX_MODE_ACPI_ID: u64 = 0x0240;
pub const SI_ACPI_MUX_PART_ACPI_ID: u64 = 0x0250;
pub const SI_ACPI_MUX_STATE_ACPI_ID: u64 = 0x0260;
pub const SI_ACPI_CAPS_STATUS: u64 = 0x0270;
pub const SI_PCIE_FLAGS: u64 = 0x1000;
pub const SI_GPU_PHYS_ADDR: u64 = 0x1010;
pub const SI_NV_DOMAIN_BUS_DEVICE_FUNC: u64 = 0x1020;
pub const SI_SIM_ACCESS_BUF_PHYS_ADDR: u64 = 0x1021;
pub const SI_NOTIFY_OP_SHARED_SURF_PHYS_ADDR: u64 = 0x1022;
pub const SI_PCIE_ATOMICS_OP_MASK: u64 = 0x1030;
pub const SI_CONSOLE_MEM_SIZE: u64 = 0x1031;
pub const SI_CL_FLAGS: u64 = 0x1033;
pub const SI_SYS_TIMER_OFFSET_NS: u64 = 0x1040;
pub const SI_VF_FIRST_BAR0_ADDRESS: u64 = 0x1050;
pub const SI_FHB_BUSINFO: u64 = 0x1090;
pub const SI_KERNEL_DRIVER_NAME: u64 = 0x1100;
pub const SI_KERNEL_DRIVER_VERSION_STRING: u64 = 0x1101;
pub const SI_KERNEL_DRIVER_CHANGELIST: u64 = 0x1102;
pub const SI_UNSTABLE_INTERFACE_SUPPORT: u64 = 0x1110;
pub const SI_REGKEY_NAME: u64 = 0x3070;
pub const SI_REGKEY_VALUE_U32: u64 = 0x3071;
pub const SI_REGKEY_VALUE_STRING: u64 = 0x3072;
pub const SI_REGKEY_VALUE_BINARY: u64 = 0x3073;
pub const SI_REGKEY_NAME_MAX_LEN: u32 = 256;

pub const HOST_OS_TYPE_UNIX: u32 = 1;
/// `NV_GPU_DEFAULT_TIMEOUT_US_{VGPU,GRAPHICS_MODE,COMPUTE_MODE}` (g_gpu_nvoc.h).
pub const DEFAULT_TIMEOUTS_US: [u32; 3] = [1_800_000, 4_000_000, 30_000_000];
/// What an open-module build of 620.73.04 sends: `NVKV_SET_STRING8` of "NVRM" and `NV_VERSION_STRING`
/// (both with their NUL, as `sizeof` bounds them), and `NV_BUILD_CHANGELIST_NUM`, which is `NV_BUILD_CL` = 0
/// because only NVIDIA's own builds define `NV_BUILDMEISTER_BLD`.
pub const DRIVER_NAME: &[u8] = b"NVRM\0";
pub const DRIVER_VERSION: &[u8] = b"620.73.04\0";
pub const DRIVER_CHANGELIST: u32 = 0;
/// `UNSTABLE_INTERFACE_SUPPORT_RPC | _EVENTS`.
pub const UNSTABLE_INTERFACE_SUPPORT: u32 = 0x3;

/// `_kgspPrepareSystemInfo`: `encodedSystemInfoKeyLimit` = 64 KiB of words.
pub const SYSTEM_INFO_KEY_LIMIT: u32 = 65536 / 8;

// NV_STATUS values the encoder returns.
pub const NV_OK: u32 = 0;
pub const NV_ERR_BUFFER_TOO_SMALL: u32 = 0x02;
pub const NV_ERR_INVALID_ARGUMENT: u32 = 0x1f;
pub const NV_ERR_INVALID_STATE: u32 = 0x40;

// PACKED_REGISTRY_TABLE (g_os_nvoc.h)
const REG_ENTRY_BYTES: usize = 16;
const REG_TYPE_DWORD: u8 = 1;
const REG_TYPE_BINARY: u8 = 2;
const REG_TYPE_STRING: u8 = 3;

/// `BUSINFO` of the first host bridge or the chipset (`clSyncWithGsp`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BusInfo {
    pub device_id: u16,
    pub vendor_id: u16,
    pub subdevice_id: u16,
    pub subvendor_id: u16,
    pub revision_id: u8,
}

impl BusInfo {
    /// `NVGMC_SI_BUSINFO_*`: device, vendor, subdevice, subvendor in 16-bit fields from bit 0.
    pub fn packed(&self) -> u64 {
        u64::from(self.device_id)
            | u64::from(self.vendor_id) << 16
            | u64::from(self.subdevice_id) << 32
            | u64::from(self.subvendor_id) << 48
    }
}

/// The `KernelBif` state, sent only when the GPU has one (always, for a discrete GPU).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bif {
    /// `kbifGetPciConfigSpacePriMirror_HAL`; zero when it fails (Blackwell and later).
    pub pci_config_mirror_base: u32,
    pub pci_config_mirror_size: u32,
    pub mnoc_available: bool,
    pub flr_supported: bool,
    pub power_control_present: bool,
    pub bar0_64b_supported: bool,
    pub chipset_l1ss_enable: u32,
    pub power_control_value: u32,
    pub pf0_device_control2: u32,
    pub link_cap: u32,
    pub atomics_op_mask: u64,
    pub atomics_cpl_dev_cap_mask: u32,
}

/// The core-logic state (`clSyncWithGsp`), sent when RM has an `OBJCL`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CoreLogic {
    pub pdb_properties: u64,
    pub chipset_id: u32,
    pub fhb: BusInfo,
    pub chipset: BusInfo,
}

/// One `MUX_METHOD_DATA_ELEMENT`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MuxElement {
    pub acpi_id: u32,
    pub mode: u32,
    pub status: u32,
}

/// Row `i` of the three MUX tables (mode, part, state).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MuxRow {
    pub mode: MuxElement,
    pub part: MuxElement,
    pub state: MuxElement,
}

/// `ACPI_METHOD_DATA`, sent when `bValid`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Acpi<'a> {
    pub dod_status: u32,
    /// `acpiIdList[0 .. acpiIdListLen / 4]`.
    pub dod_ids: &'a [u32],
    pub jt_status: u32,
    pub jt_caps: u32,
    pub jt_rev_id: u16,
    pub jt_sbios_caps: bool,
    /// `tableLen` rows.
    pub mux: &'a [MuxRow],
    pub caps_status: u32,
    pub optimus_caps: u32,
}

/// `NVGMC_SI_PCIE_FLAGS` bits other than the four that come from `Bif`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PcieFlags {
    pub gpu_behind_bridge: bool,
    pub upstream_l0s_unsupported: bool,
    pub upstream_l1_unsupported: bool,
    pub upstream_l1_por_supported: bool,
    pub upstream_l1_por_mobile_only: bool,
    pub is_cxl_device: bool,
    pub upstream_address_valid: bool,
}

/// `NVGMC_SI_PLATFORM_FLAGS`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlatformFlags {
    pub system_has_mux: bool,
    pub is_passthru: bool,
    pub is_primary: bool,
    pub is_grid_build: bool,
    pub s0ix_support: bool,
    pub enable_dyn_gran_page_arrays: bool,
    pub reserve_zero_fb_addr_as_region: bool,
}

/// `NVGMC_SI_FEATURE_FLAGS` inputs. `DEFAULT_CHANNEL_INTERLEAVED_SCHED` is always set (Unix) and
/// `GSP_NOCAT_ENABLED` never (Windows only).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FeatureFlags {
    pub unix_hdmi_frl_compliance: bool,
    pub preserve_video_mem_allocs: bool,
    pub tdisp_enabled: bool,
    pub tdr_event_supported: bool,
    /// `KernelDisplay` present: (stretch vblank capable, window channel always mapped).
    pub display: Option<(bool, bool)>,
    /// `KernelFsp` present: clock boost supported.
    pub fsp_clock_boost: Option<bool>,
}

/// Everything `_kgspEncodeSystemInfo` reads from RM state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemInfo<'a> {
    /// `idInfo.PCIDeviceID` (`device << 16 | vendor`), `PCISubDeviceID`, `PCIRevisionID`.
    pub pci_device_id: u32,
    pub pci_sub_device_id: u32,
    pub pci_revision_id: u32,
    /// BAR0, BAR1 (FB), BAR3/BAR2 (instance), I/O.
    pub gpu_phys_addr: [u64; 4],
    pub nv_domain_bus_device_func: u64,
    /// RM `OOR_ARCH` (x86_64 0, ppc64le 1, arm 2, aarch64 3, riscv64 4, none 5).
    pub oor_arch: u8,
    pub bif: Option<Bif>,
    /// Simulation only.
    pub sim_access_buf: Option<u64>,
    pub notify_op_surf: Option<u64>,
    pub console_mem_size: u64,
    pub max_user_va: u64,
    pub core_logic: Option<CoreLogic>,
    /// `osGetPageSize()`, sent as 32 bits.
    pub host_page_size: u64,
    pub acpi: Option<Acpi<'a>>,
    pub hypervisor_type: u32,
    pub virtual_config_bits: u16,
    pub vf_total: u32,
    pub vf_first_offset: u32,
    pub vf_first_bar: [u64; 3],
    pub vf_bar_64bit: [bool; 3],
    pub sys_timer_offset_ns: u64,
    pub grid_csp: u32,
    pub pcie: PcieFlags,
    pub platform: PlatformFlags,
    pub feature: FeatureFlags,
    pub driver_name: &'a [u8],
    pub driver_version: &'a [u8],
    pub driver_changelist: u32,
    /// The `PACKED_REGISTRY_TABLE` (`ga10x_gsp::write_registry` builds one).
    pub registry: &'a [u8],
}

/// `gmcapiOorArchRmToGmcapi` (gsp_static_config.h).
pub const fn host_arch(oor_arch: u8) -> u32 {
    match oor_arch {
        0 => 1, // X86_64
        1 => 2, // PPC64LE
        2 => 3, // ARM
        3 => 4, // AARCH64
        4 => 5, // RISCV64
        _ => 0, // NONE
    }
}

fn bit(b: bool, n: u32) -> u64 {
    u64::from(b) << n
}

fn seq32(e: &mut Encoder<'_>, idx: u64, key: u64, d: &[u32]) {
    // The lengths below are all 1..=4.
    let _ = e.set_seq32(idx, key, d);
}

fn seq64(e: &mut Encoder<'_>, key: u64, d: &[u64]) {
    let _ = e.set_seq64(0, key, d);
}

fn rd32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// `_kgspEncodePackedRegistryKeys`. Err is the NV_STATUS. A table that points outside itself is refused with
/// `NV_ERR_INVALID_ARGUMENT` (the C would read past it).
fn encode_registry(e: &mut Encoder<'_>, t: &[u8]) -> Result<(), u32> {
    const BAD: u32 = NV_ERR_INVALID_ARGUMENT;
    if t.is_empty() {
        return Ok(());
    }
    let n = rd32(t, 4).ok_or(BAD)?;
    for i in 0..n as usize {
        let at = i
            .checked_mul(REG_ENTRY_BYTES)
            .and_then(|x| x.checked_add(8))
            .ok_or(BAD)?;
        let name_off = rd32(t, at).ok_or(BAD)? as usize;
        let ty = *t.get(at + 4).ok_or(BAD)?;
        let data = rd32(t, at + 8).ok_or(BAD)?;
        let length = rd32(t, at + 12).ok_or(BAD)?;
        if length == 0 {
            continue;
        }
        let name_tail = t.get(name_off..).ok_or(BAD)?;
        let name_len = name_tail.iter().position(|&c| c == 0).ok_or(BAD)?;
        let name_with_nul = (name_len + 1) as u32;
        if name_with_nul > SI_REGKEY_NAME_MAX_LEN {
            return Err(NV_ERR_INVALID_ARGUMENT);
        }
        let name = &name_tail[..name_len + 1];
        let blob = || {
            (data as usize)
                .checked_add(length as usize)
                .and_then(|end| t.get(data as usize..end))
                .ok_or(BAD)
        };
        match ty {
            REG_TYPE_DWORD => {
                e.set_string8(0, SI_REGKEY_NAME, name);
                seq32(e, 0, SI_REGKEY_VALUE_U32, &[data]);
            }
            REG_TYPE_BINARY => {
                if length <= 4096 {
                    let v = blob()?;
                    e.set_string8(0, SI_REGKEY_NAME, name);
                    e.set_array8(0, SI_REGKEY_VALUE_BINARY, v);
                }
            }
            REG_TYPE_STRING => {
                let v = blob()?;
                e.set_string8(0, SI_REGKEY_NAME, name);
                e.set_string8(0, SI_REGKEY_VALUE_STRING, v);
            }
            _ => return Err(NV_ERR_INVALID_STATE),
        }
    }
    Ok(())
}

/// `_kgspEncodeSystemInfo` into `out` with `kvLimit` = `kv_limit` words: (NV_STATUS, `*pOutCount`). The count
/// is the encoded length even when it exceeds the limit (`NV_ERR_BUFFER_TOO_SMALL`), and 0 when the registry is
/// refused.
pub fn encode_system_info(s: &SystemInfo<'_>, out: &mut [u8], kv_limit: u32) -> (u32, u32) {
    let mut e = Encoder::begin(Some(out), 0, u64::from(kv_limit));
    let mut pcie_flags = 0u64;

    seq32(
        &mut e,
        0,
        SI_PCI_DEVICE_ID,
        &[s.pci_device_id, s.pci_sub_device_id, s.pci_revision_id],
    );
    seq64(&mut e, SI_GPU_PHYS_ADDR, &s.gpu_phys_addr);
    seq64(
        &mut e,
        SI_NV_DOMAIN_BUS_DEVICE_FUNC,
        &[s.nv_domain_bus_device_func],
    );
    seq32(&mut e, 0, SI_HOST_ARCH, &[host_arch(s.oor_arch)]);
    seq32(&mut e, 0, SI_HOST_OS_TYPE, &[HOST_OS_TYPE_UNIX]);

    if let Some(b) = &s.bif {
        seq32(
            &mut e,
            0,
            SI_PCI_CONFIG_MIRROR_BASE,
            &[b.pci_config_mirror_base, b.pci_config_mirror_size],
        );
        pcie_flags |= bit(b.mnoc_available, 3)
            | bit(b.flr_supported, 1)
            | bit(b.power_control_present, 8)
            | bit(b.bar0_64b_supported, 2);
        seq32(&mut e, 0, SI_CHIPSET_L1SS_ENABLE, &[b.chipset_l1ss_enable]);
        seq32(
            &mut e,
            0,
            SI_PCIE_POWER_CONTROL_VALUE,
            &[b.power_control_value, b.pf0_device_control2, b.link_cap],
        );
        seq64(&mut e, SI_PCIE_ATOMICS_OP_MASK, &[b.atomics_op_mask]);
        seq32(
            &mut e,
            0,
            SI_PCIE_ATOMICS_CPL_DEV_CAP_MASK,
            &[b.atomics_cpl_dev_cap_mask],
        );
    }
    if let Some(a) = s.sim_access_buf {
        seq64(&mut e, SI_SIM_ACCESS_BUF_PHYS_ADDR, &[a]);
    }
    if let Some(a) = s.notify_op_surf {
        seq64(&mut e, SI_NOTIFY_OP_SHARED_SURF_PHYS_ADDR, &[a]);
    }
    seq64(
        &mut e,
        SI_CONSOLE_MEM_SIZE,
        &[s.console_mem_size, s.max_user_va],
    );

    if let Some(c) = &s.core_logic {
        seq64(&mut e, SI_CL_FLAGS, &[c.pdb_properties]);
        seq64(
            &mut e,
            SI_FHB_BUSINFO,
            &[c.fhb.packed(), c.chipset.packed()],
        );
        seq32(
            &mut e,
            0,
            SI_FHB_BUSINFO_REVISION_ID,
            &[
                u32::from(c.fhb.revision_id),
                u32::from(c.chipset.revision_id),
            ],
        );
        seq32(&mut e, 0, SI_CHIPSET, &[c.chipset_id]);
    }

    seq32(&mut e, 0, SI_HOST_PAGE_SIZE, &[s.host_page_size as u32]);
    seq32(&mut e, 0, SI_DEFAULT_TIMEOUT_US_VGPU, &DEFAULT_TIMEOUTS_US);

    if let Some(a) = &s.acpi {
        seq32(&mut e, 0, SI_ACPI_DOD_STATUS, &[a.dod_status]);
        e.set_array32(0, SI_ACPI_DOD_ACPI_IDS, a.dod_ids);
        seq32(
            &mut e,
            0,
            SI_ACPI_JT_STATUS,
            &[
                a.jt_status,
                a.jt_caps,
                u32::from(a.jt_rev_id),
                u32::from(a.jt_sbios_caps),
            ],
        );
        seq32(&mut e, 0, SI_ACPI_MUX_TABLE_LEN, &[a.mux.len() as u32]);
        for (i, row) in a.mux.iter().enumerate() {
            let i = i as u64;
            for (key, m) in [
                (SI_ACPI_MUX_MODE_ACPI_ID, &row.mode),
                (SI_ACPI_MUX_PART_ACPI_ID, &row.part),
                (SI_ACPI_MUX_STATE_ACPI_ID, &row.state),
            ] {
                seq32(&mut e, i, key, &[m.acpi_id, m.mode, m.status]);
            }
        }
        seq32(
            &mut e,
            0,
            SI_ACPI_CAPS_STATUS,
            &[a.caps_status, a.optimus_caps],
        );
    }

    seq32(
        &mut e,
        0,
        SI_HYPERVISOR_TYPE,
        &[s.hypervisor_type, u32::from(s.virtual_config_bits)],
    );
    seq32(&mut e, 0, SI_VF_TOTAL_VFS, &[s.vf_total, s.vf_first_offset]);
    seq64(&mut e, SI_VF_FIRST_BAR0_ADDRESS, &s.vf_first_bar);
    seq64(&mut e, SI_SYS_TIMER_OFFSET_NS, &[s.sys_timer_offset_ns]);
    seq32(&mut e, 0, SI_GRID_BUILD_CSP, &[s.grid_csp]);

    let p = &s.pcie;
    pcie_flags |= bit(p.gpu_behind_bridge, 0)
        | bit(p.upstream_l0s_unsupported, 4)
        | bit(p.upstream_l1_unsupported, 5)
        | bit(p.upstream_l1_por_supported, 6)
        | bit(p.upstream_l1_por_mobile_only, 7)
        | bit(p.is_cxl_device, 9)
        | bit(p.upstream_address_valid, 10);
    let q = &s.platform;
    let platform_flags = bit(q.system_has_mux, 0)
        | bit(q.is_passthru, 1)
        | bit(q.is_primary, 2)
        | bit(q.s0ix_support, 4)
        | bit(q.enable_dyn_gran_page_arrays, 6)
        | bit(q.is_grid_build, 3)
        | bit(q.reserve_zero_fb_addr_as_region, 7);
    let f = &s.feature;
    let mut feature_flags = bit(f.unix_hdmi_frl_compliance, 0)
        | bit(true, 8) // DEFAULT_CHANNEL_INTERLEAVED_SCHED: RMCFG_FEATURE_PLATFORM_UNIX
        | bit(f.preserve_video_mem_allocs, 1)
        | bit(f.tdisp_enabled, 7)
        | bit(f.tdr_event_supported, 2);
    if let Some((stretch_vblank, window_mapped)) = f.display {
        feature_flags |= bit(stretch_vblank, 3) | bit(window_mapped, 6);
    }
    if let Some(boost) = f.fsp_clock_boost {
        feature_flags |= bit(boost, 4);
    }
    let vf_flags =
        bit(s.vf_bar_64bit[0], 0) | bit(s.vf_bar_64bit[1], 1) | bit(s.vf_bar_64bit[2], 2);
    seq64(
        &mut e,
        SI_PCIE_FLAGS,
        &[pcie_flags, platform_flags, feature_flags, vf_flags],
    );

    e.set_string8(0, SI_KERNEL_DRIVER_NAME, s.driver_name);
    e.set_string8(0, SI_KERNEL_DRIVER_VERSION_STRING, s.driver_version);
    seq32(
        &mut e,
        0,
        SI_KERNEL_DRIVER_CHANGELIST,
        &[s.driver_changelist],
    );
    seq32(
        &mut e,
        0,
        SI_UNSTABLE_INTERFACE_SUPPORT,
        &[UNSTABLE_INTERFACE_SUPPORT],
    );

    if let Err(status) = encode_registry(&mut e, s.registry) {
        return (status, 0);
    }
    let end = e.end();
    let count = end as u32;
    if end > u64::from(kv_limit) {
        return (NV_ERR_BUFFER_TOO_SMALL, count);
    }
    (NV_OK, count)
}

// ---- GMCAPI (gmcapi_base.h, gmcapi_table.h, gmcapi_impl.c, gpuSendGmcRpc_KERNEL) ----
//
// A GMCAPI message is the NVDM payload of a queue element of type NVDM_TYPE_GMCAPI: a 40-byte GMCAPI_HEADER,
// then `size` bytes of data. The kernel driver's commands (GMCAPI_PHYSICAL) go to GSP-RM; GSP-RM's events
// (GMCAPI_KERNEL) come back on the status queue, all fire-and-forget. GSP-RM 620 has no GSP_INIT_DONE event
// and no CPU-sequencer RPC: the GSP_INIT response ends the boot handshake, and EXEC_HS_BINARY replaces the
// sequencer.

pub const GMCAPI_HEADER_BYTES: usize = 40;
const GMCAPI_OFF_COMMAND: usize = 0;
const GMCAPI_OFF_SIZE: usize = 4;
const GMCAPI_OFF_SEQUENCE: usize = 8;
/// `request.max_response_size` in a request, `response.status` in a response.
const GMCAPI_OFF_MAX_OR_STATUS: usize = 16;
pub const GMCAPI_FLAGS_RESPONSE: u32 = 0x0100_0000;
pub const GMCAPI_COMMAND_ID_MASK: u32 = 0x00ff_ffff;

pub const GMCAPI_CMD_GSP_INIT: u32 = 0x0001_0001;
pub const GMCAPI_CMD_EXEC_GENERIC_BOOTLOADER: u32 = 0x0001_0002;
pub const GMCAPI_CMD_EXEC_HS_BINARY: u32 = 0x0001_0003;
pub const GMCAPI_CMD_GSP_SUSPEND: u32 = 0x0001_0004;
pub const GMCAPI_CMD_GSP_RESUME_DONE: u32 = 0x0001_0005;
pub const GMCAPI_CMD_MMU_FAULT_QUEUED: u32 = 0x0004_0001;
pub const GMCAPI_CMD_GR_GET_GOLDEN_CTX_IMAGE_INFO: u32 = 0x0005_0001;
pub const GMCAPI_CMD_GR_COPY_GOLDEN_CTX_IMAGE: u32 = 0x0005_0002;

/// `kgspSendInitRpcs_IMPL`: the static-info response buffer.
pub const GSP_INIT_MAX_RESPONSE: u32 = 48 * 1024;

pub const NV_ERR_GMCAPI_INVALID_COMMAND_ID: u32 = 0x92;
pub const NV_ERR_GMCAPI_REQUEST_SIZE_TOO_SMALL: u32 = 0x94;
pub const NV_ERR_GMCAPI_INTERNAL_RM_ERROR: u32 = 0x9e;

fn put32(b: &mut [u8], off: usize, v: u32) -> Option<()> {
    let s = b.get_mut(off..off.checked_add(4)?)?;
    for (i, d) in s.iter_mut().enumerate() {
        *d = core::hint::black_box((v >> (8 * i)) as u8);
    }
    Some(())
}

fn rd64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from(rd32(b, off)?) | u64::from(rd32(b, off.checked_add(4)?)?) << 32)
}

/// `gpuSendGmcRpc_KERNEL`: the header of a request whose `payload_len` data bytes the caller has placed (or
/// will place) at `out[GMCAPI_HEADER_BYTES..]`. The header is zeroed first, so `reserved` is zero.
pub fn write_gmcapi_request(
    out: &mut [u8],
    command: u32,
    sequence: u64,
    payload_len: u32,
    max_response: u32,
) -> Option<()> {
    let h = out.get_mut(..GMCAPI_HEADER_BYTES)?;
    for d in h.iter_mut() {
        *d = core::hint::black_box(0);
    }
    put32(h, GMCAPI_OFF_SEQUENCE, sequence as u32)?;
    put32(h, GMCAPI_OFF_SEQUENCE + 4, (sequence >> 32) as u32)?;
    put32(h, GMCAPI_OFF_COMMAND, command)?;
    put32(h, GMCAPI_OFF_SIZE, payload_len)?;
    put32(h, GMCAPI_OFF_MAX_OR_STATUS, max_response)
}

/// A received `GMCAPI_HEADER`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GmcapiHeader {
    pub command: u32,
    pub size: u32,
    pub sequence: u64,
    /// `response.status` (or `request.max_response_size` in a request).
    pub status: u32,
}

impl GmcapiHeader {
    pub fn read(b: &[u8]) -> Option<Self> {
        Some(Self {
            command: rd32(b, GMCAPI_OFF_COMMAND)?,
            size: rd32(b, GMCAPI_OFF_SIZE)?,
            sequence: rd64(b, GMCAPI_OFF_SEQUENCE)?,
            status: rd32(b, GMCAPI_OFF_MAX_OR_STATUS)?,
        })
    }

    /// `GMCAPI_HEADER_COMMAND_ID`.
    pub fn id(&self) -> u32 {
        self.command & GMCAPI_COMMAND_ID_MASK
    }

    /// `_kgspRpcDrainOneEvent`: the response the caller waits for. Command 0 never matches; the expected
    /// sequence is the 32-bit value `kgspSendRpc` recorded. Anything else is an event.
    pub fn answers(&self, expected_cmd: u32, expected_seq: u32) -> bool {
        expected_cmd != 0 && self.id() == expected_cmd && self.sequence == u64::from(expected_seq)
    }

    /// `gpuSendGmcRpc_KERNEL` after the response: Ok(data bytes to copy, 0 when the status is not NV_OK), or the
    /// status to return. A response longer than the caller's buffer is `NV_ERR_GMCAPI_INTERNAL_RM_ERROR`.
    pub fn response(&self, max_out: u32) -> Result<u32, u32> {
        if self.size > max_out {
            return Err(NV_ERR_GMCAPI_INTERNAL_RM_ERROR);
        }
        if self.status != NV_OK {
            return Err(self.status);
        }
        Ok(self.size)
    }
}

/// The GSP-RM -> kernel commands the kernel side accepts on AD10x.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GmcapiEvent {
    ExecHsBinary,
    GspResumeDone,
    MmuFaultQueued,
}

/// `gmcapiDispatch` for an event (`gmcapiCommand(cmd, data, size)`, local handler): the event, or the status.
/// `EXEC_GENERIC_BOOTLOADER` has no AD10x HAL (`kgspLoadAndExecuteGenericBootloader` is bound for TU10x/GA100
/// only) and the vGPU events need a vGPU host; both are refused as `NV_ERR_GMCAPI_INVALID_COMMAND_ID`, as is a
/// GMCAPI_PHYSICAL command, which the C would send back to GSP-RM.
pub fn gmcapi_event(cmd: u32, size: u32) -> Result<GmcapiEvent, u32> {
    let (ev, need) = match cmd {
        GMCAPI_CMD_EXEC_HS_BINARY => (GmcapiEvent::ExecHsBinary, HS_PARAMS_BYTES as u32),
        GMCAPI_CMD_GSP_RESUME_DONE => (GmcapiEvent::GspResumeDone, 8),
        GMCAPI_CMD_MMU_FAULT_QUEUED => (GmcapiEvent::MmuFaultQueued, 0),
        _ => return Err(NV_ERR_GMCAPI_INVALID_COMMAND_ID),
    };
    if size < need {
        return Err(NV_ERR_GMCAPI_REQUEST_SIZE_TOO_SMALL);
    }
    Ok(ev)
}

/// `GspLoadExecHsBinaryParams` (rmgspseq.h).
pub const HS_PARAMS_BYTES: usize = 0x50;

/// What `kgspLoadAndExecuteHsBinary_GA102` loads: IMEM and DMEM images in FB (TRANSCFG LOCAL_FB, BAR2_FN0),
/// then the BROM PKC registers, MAILBOX0 = FLCN_ERR_BINARY_NOT_STARTED, BOOTVEC = `imem_va`, start, wait for
/// halt, then the RISC-V core resume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HsBinaryParams {
    pub imem_phys_addr: u64,
    pub dmem_phys_addr: u64,
    pub imem_va: u32,
    pub imem_pa: u32,
    pub imem_size: u32,
    pub dmem_va: u32,
    pub dmem_pa: u32,
    pub dmem_size: u32,
    pub hs_sig_dmem_addr: u32,
    pub engine_id_mask: u32,
    pub ucode_id: u32,
}

impl HsBinaryParams {
    pub fn read(b: &[u8]) -> Option<Self> {
        Some(Self {
            imem_phys_addr: rd64(b, 0x00)?,
            dmem_phys_addr: rd64(b, 0x08)?,
            imem_va: rd32(b, 0x20)?,
            imem_pa: rd32(b, 0x24)?,
            imem_size: rd32(b, 0x28)?,
            dmem_va: rd32(b, 0x2c)?,
            dmem_pa: rd32(b, 0x30)?,
            dmem_size: rd32(b, 0x34)?,
            hs_sig_dmem_addr: rd32(b, 0x38)?,
            engine_id_mask: rd32(b, 0x3c)?,
            ucode_id: rd32(b, 0x40)?,
        })
    }
}

// ---- From the 580 path's inputs ----

/// Where `nv_rs_ga10x_fill_acpi_sysinfo` (kernel-open/nvidia/ga10x_adapter.c) writes `acpiMethodData` and
/// `bIsPrimary` in the 580 `GspSystemInfo` bytes. The MUX tables are `chipset_ids::sysinfo_580`.
pub mod acpi_580 {
    pub const VALID: usize = 0x0a0;
    pub const DOD_STATUS: usize = 0x0a4;
    /// `acpiIdListLen`, in bytes.
    pub const DOD_LEN: usize = 0x0a8;
    pub const DOD_IDS: usize = 0x0ac;
    pub const DOD_MAX: usize = 16;
    pub const JT_STATUS: usize = 0x0ec;
    pub const JT_CAPS: usize = 0x0f0;
    pub const JT_REV_ID: usize = 0x0f4;
    pub const JT_SBIOS_CAPS: usize = 0x0f6;
    pub const CAPS_STATUS: usize = 0x33c;
    pub const OPTIMUS_CAPS: usize = 0x340;
    pub const IS_PRIMARY: usize = 0x380;
}

/// `OOR_ARCH` of the host this is built for (`OOR_ARCH_X86_64` 0, `OOR_ARCH_AARCH64` 3).
pub const fn host_oor_arch() -> u8 {
    if cfg!(target_arch = "aarch64") {
        3
    } else if cfg!(target_arch = "x86_64") {
        0
    } else {
        5
    }
}

/// The 620 system info from what the 580 path sends: `s` (`ga10x_gsp::write_system_info`'s input), `sysinfo`
/// (the 580 `GspSystemInfo` bytes after `nv_rs_ga10x_fill_acpi_sysinfo` and `chipset_ids::write_mux_580`; its
/// ACPI, MUX and `bIsPrimary` bytes are read), `chipset` (the chipset search run the 620 way,
/// `chipset_ids::find_chipset(.., Rm::R620)`: it differs from 580's) and `registry` (a `PACKED_REGISTRY_TABLE`).
/// The DOD IDs and MUX rows are copied into `dod` and `mux`.
///
/// Both versions take the DBDF from `busInfo.nvDomainBusDeviceFunc`, and bit 0 of the core-logic flags is
/// `PCIE_CONFIG_ACCESSIBLE` in both (`clSyncWithGsp`), so those carry over. `_acpiCacheMethodData` builds the MUX
/// rows the same way in both. Everything else the 580 path leaves zero stays zero or absent here.
pub fn system_info_from_580<'a>(
    s: &crate::gpu::ga10x_gsp::SystemInfo,
    sysinfo: &[u8],
    chipset: &crate::gpu::chipset_ids::ChipsetIds,
    dod: &'a mut [u32; acpi_580::DOD_MAX],
    mux: &'a mut [MuxRow; crate::gpu::chipset_ids::MUX_MAX],
    registry: &'a [u8],
) -> SystemInfo<'a> {
    use acpi_580 as a;
    let r32 = |off: usize| rd32(sysinfo, off).unwrap_or(0);
    let r8 = |off: usize| sysinfo.get(off).copied().unwrap_or(0);
    let valid = r8(a::VALID) != 0;
    let dod_n = (r32(a::DOD_LEN) as usize / 4).min(a::DOD_MAX);
    for (i, d) in dod.iter_mut().enumerate() {
        *d = if i < dod_n {
            r32(a::DOD_IDS + 4 * i)
        } else {
            0
        };
    }
    let dod: &'a [u32; acpi_580::DOD_MAX] = dod;
    let mux_n = crate::gpu::chipset_ids::read_mux_580(sysinfo, mux);
    let mux: &'a [MuxRow; crate::gpu::chipset_ids::MUX_MAX] = mux;
    SystemInfo {
        pci_device_id: u32::from(s.device) << 16 | u32::from(s.vendor),
        pci_sub_device_id: u32::from(s.subsystem_device) << 16 | u32::from(s.subsystem_vendor),
        pci_revision_id: u32::from(s.revision),
        gpu_phys_addr: [s.bar0, s.bar1, s.bar3, s.io],
        nv_domain_bus_device_func: s.bdf,
        oor_arch: host_oor_arch(),
        bif: Some(Bif {
            pci_config_mirror_base: s.pci_config_mirror_base,
            pci_config_mirror_size: s.pci_config_mirror_size,
            flr_supported: s.flr_supported,
            bar0_64b_supported: s.bar0_64b,
            link_cap: s.link_cap,
            ..Bif::default()
        }),
        max_user_va: s.max_user_va,
        core_logic: Some(CoreLogic {
            pdb_properties: 1,
            chipset_id: chipset.chipset,
            fhb: chipset.fhb,
            chipset: chipset.chipset_id,
        }),
        host_page_size: s.host_page_size,
        acpi: valid.then(|| Acpi {
            dod_status: r32(a::DOD_STATUS),
            dod_ids: &dod[..dod_n],
            jt_status: r32(a::JT_STATUS),
            jt_caps: r32(a::JT_CAPS),
            jt_rev_id: r32(a::JT_REV_ID) as u16,
            jt_sbios_caps: r8(a::JT_SBIOS_CAPS) != 0,
            mux: &mux[..mux_n],
            caps_status: r32(a::CAPS_STATUS),
            optimus_caps: r32(a::OPTIMUS_CAPS),
        }),
        pcie: PcieFlags {
            gpu_behind_bridge: s.behind_bridge,
            ..PcieFlags::default()
        },
        platform: PlatformFlags {
            is_passthru: s.is_passthru,
            is_primary: r8(a::IS_PRIMARY) != 0,
            ..PlatformFlags::default()
        },
        driver_name: DRIVER_NAME,
        driver_version: DRIVER_VERSION,
        driver_changelist: DRIVER_CHANGELIST,
        registry,
        ..SystemInfo::default()
    }
}

// ---- The GSP_INIT response: static info (`_kgspDecodeGspStaticInfo`, kernel_gsp.c) ----

// NVGMC_SC_* keys (gmcapi_gsp_config.h, gmcapi_gsp_config_unstable.h).
pub const SC_SKU_BOARD_ID: u64 = 0x0001;
pub const SC_SKU_CONFIG_VERSION: u64 = 0x0002;
pub const SC_SKU_BUSINESS_CYCLE: u64 = 0x0003;
pub const SC_CHIP_SUB_REV: u64 = 0x0004;
pub const SC_EMULATION_REV1: u64 = 0x0005;
pub const SC_FB_REGION_COUNT: u64 = 0x0010;
pub const SC_FB_REGION_PERFORMANCE: u64 = 0x0011;
pub const SC_FB_REGION_FLAGS: u64 = 0x0012;
pub const SC_FB_REGION_TAG: u64 = 0x0013;
pub const SC_PDI: u64 = 0x0020;
pub const SC_GC6_RTD3_TOTAL_BOARD_POWER: u64 = 0x0030;
pub const SC_GC6_RTD3_PERST_DELAY: u64 = 0x0031;
pub const SC_VBIOS_SUB_VENDOR: u64 = 0x0050;
pub const SC_VBIOS_SUB_DEVICE: u64 = 0x0051;
pub const SC_VBIOS_REVISION: u64 = 0x0052;
pub const SC_VBIOS_OEM_REVISION: u64 = 0x0053;
pub const SC_SRIOV_MAX_GFID: u64 = 0x0200;
pub const SC_VGX_VERSION: u64 = 0x0210;
pub const SC_INTERNAL_CLIENT_HANDLE: u64 = 0x0ff0;
pub const SC_INTERNAL_DEVICE_HANDLE: u64 = 0x0ff1;
pub const SC_INTERNAL_SUBDEVICE_HANDLE: u64 = 0x0ff2;
pub const SC_BRANDING: u64 = 0x1000;
pub const SC_MISC_FEATURES: u64 = 0x1001;
pub const SC_POWER_FEATURES: u64 = 0x1002;
pub const SC_FB_LENGTH: u64 = 0x1010;
pub const SC_FB_REGION_BASE: u64 = 0x1011;
pub const SC_FB_REGION_LIMIT: u64 = 0x1012;
pub const SC_FB_REGION_RESERVED: u64 = 0x1013;
pub const SC_BAR1_PDE_BASE: u64 = 0x1020;
pub const SC_BAR2_PDE_BASE: u64 = 0x1021;
pub const SC_ECID_INFO: u64 = 0x1040;
pub const SC_VMMU_SEGMENT_SIZE: u64 = 0x1050;
pub const SC_WPR_LAYOUT_NON_WPR_HEAP_OFFSET: u64 = 0x1080;
pub const SC_WPR_LAYOUT_FRTS_OFFSET: u64 = 0x1081;
pub const SC_ENGINE_MASK: u64 = 0x1100;
pub const SC_SRIOV_BAR0_SIZE: u64 = 0x1200;
pub const SC_SRIOV_BAR1_SIZE: u64 = 0x1201;
pub const SC_SRIOV_BAR2_SIZE: u64 = 0x1202;
pub const SC_GPU_NAME_STRING: u64 = 0x2000;
pub const SC_GPU_SHORT_NAME_STRING: u64 = 0x2001;
pub const SC_GPU_GID_SHA1: u64 = 0x2002;
pub const SC_CHIP_SKU: u64 = 0x2003;
pub const SC_CHIP_SKU_MODIFIER: u64 = 0x2004;
pub const SC_PROJECT: u64 = 0x2005;
pub const SC_PROJECT_SKU: u64 = 0x2006;
pub const SC_PROJECT_SKU_MODIFIER: u64 = 0x2007;
pub const SC_CDP: u64 = 0x2008;

// Single-bit fields of the BRANDING, MISC_FEATURES, POWER_FEATURES and FB_REGION_FLAGS values.
pub const BRANDING_IS_QUADRO_GENERIC: u32 = 0;
pub const BRANDING_IS_QUADRO_AD: u32 = 1;
pub const BRANDING_IS_NVIDIA_NVS: u32 = 2;
pub const BRANDING_IS_VGX: u32 = 3;
pub const BRANDING_IS_TESLA: u32 = 4;
pub const BRANDING_IS_TITAN: u32 = 5;
pub const BRANDING_IS_MOBILE: u32 = 6;
pub const BRANDING_IS_GEFORCE_SMB: u32 = 7;
pub const BRANDING_IS_CMP_SKU: u32 = 8;
pub const MISC_IS_MIG_SUPPORTED: u32 = 0;
pub const MISC_IS_SELF_HOSTED: u32 = 1;
pub const MISC_IS_ATS_SUPPORTED: u32 = 2;
pub const MISC_IS_GPU_UEFI: u32 = 3;
pub const MISC_IS_EFI_INIT: u32 = 4;
pub const MISC_IS_BUS_RESET_REQUIRED: u32 = 5;
pub const MISC_IS_PAGE_RETIREMENT_SUPPORTED: u32 = 6;
pub const MISC_IS_SPLIT_VAS_BETWEEN_SERVER_CLIENT_RM: u32 = 7;
pub const MISC_IS_CL_ROOTPORT_NEEDS_NOSNOOP_WAR: u32 = 8;
pub const MISC_IS_POISON_FUSE_ENABLED: u32 = 9;
pub const MISC_IS_SYS_L2_CACHE_COHERENT: u32 = 10;
pub const POWER_IS_GC6_RTD3_ALLOWED: u32 = 0;
pub const POWER_IS_GC8_RTD3_ALLOWED: u32 = 1;
pub const POWER_IS_GCOFF_RTD3_ALLOWED: u32 = 2;
pub const POWER_IS_GCOFF_LEGACY_ALLOWED: u32 = 3;
pub const FB_REGION_IS_COMPRESSION_SUPPORTED: u32 = 0;
pub const FB_REGION_IS_ISO_SUPPORTED: u32 = 1;
pub const FB_REGION_IS_PROTECTED: u32 = 2;

/// `NV2080_CTRL_CMD_FB_GET_FB_REGION_INFO_MAX_ENTRIES`.
pub const FB_REGION_MAX: usize = 16;
/// `NVGPU_ENGINE_CAPS_MASK_ARRAY_MAX`: `(RM_ENGINE_TYPE_LAST (0x54) - 1) / 32 + 1`; RM_ENGINE_TYPE numbering is the
/// same in 580 and 620.
pub const ENGINE_CAPS_WORDS: usize = 3;
/// Upper bound of `kgspSendInitRpcs`' response buffer, in words.
pub const STATIC_INFO_MAX_WORDS: u32 = 48 * 1024 / 8;

/// `_NV_ENGINE_MAPPINGS` (gpu_engine_type.c) as runs: GMC engine type, how many indices map, the RM engine type of
/// index 0. The `__decomp__` rows are `NV_MAP_NOTHING` in the GMC-to-RM direction.
const GMC_TO_RM: [(u32, u32, u32); 19] = [
    (1, 8, 0x01),  // GR0..7
    (2, 20, 0x09), // COPY0..19
    (3, 8, 0x1d),  // NVDEC0..7
    (4, 4, 0x25),  // NVENC0..3
    (5, 1, 0x29),  // VP
    (6, 1, 0x2a),  // ME
    (7, 1, 0x2b),  // PPP
    (8, 1, 0x2c),  // MPEG
    (9, 1, 0x2d),  // SW
    (10, 1, 0x2e), // TSEC
    (11, 1, 0x2f), // VIC
    (12, 1, 0x30), // MP
    (13, 1, 0x31), // SEC2
    (14, 1, 0x32), // HOST
    (15, 1, 0x33), // DPU
    (16, 1, 0x34), // PMU
    (17, 1, 0x35), // FBFLCN
    (18, 8, 0x36), // NVJPEG0..7
    (19, 2, 0x3e), // OFA0..1
];

/// `gpuGetRmEngineTypeFromGMCEngineId` for `NVGMC_ENGINE_ID_NUM(ty, index)`: the RM engine type, or None for
/// `RM_ENGINE_TYPE_NULL`. The ID keeps 16 bits of the type and of the index.
pub fn rm_engine_type(gmc_type: u32, index: u32) -> Option<u32> {
    let (ty, index) = (gmc_type & 0xffff, index & 0xffff);
    GMC_TO_RM
        .iter()
        .find(|r| r.0 == ty && index < r.1)
        .map(|r| r.2 + index)
}

/// `NV2080_CTRL_CMD_FB_GET_FB_REGION_FB_REGION_INFO`, as far as the decoder sets it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FbRegion {
    pub base: u64,
    pub limit: u64,
    pub reserved: u64,
    pub performance: u32,
    /// The last FB_REGION_FLAGS value; `supportCompressed`, `supportISO` and `bProtected` are its bits 0-2.
    pub flags: u32,
    /// `NV2080_FB_REGION_TAG`.
    pub tag: u32,
}

impl FbRegion {
    pub const fn flag(&self, bit: u32) -> bool {
        (self.flags >> bit) & 1 != 0
    }
}

/// `GspStaticConfigInfo` as `_kgspStaticInfoKeyHandler` fills it, plus the two values it stores outside it
/// (`pGpu->vmmuSegmentSize` and the RPC IP version). The BRANDING, MISC_FEATURES and POWER_FEATURES keys each set a
/// group of `NvBool`s from bits of one value; the value is kept and `branding(bit)` etc. read the bits back.
///
/// About 1.3 KiB: keep it off the kernel stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticConfig {
    pub gid: [u8; 256],
    pub board_id: u32,
    pub chip_sku: [u8; 9],
    pub chip_sku_mod: [u8; 5],
    pub sku_config_version: u32,
    pub project: [u8; 5],
    pub project_sku: [u8; 5],
    pub cdp: [u8; 6],
    pub project_sku_mod: [u8; 2],
    pub business_cycle: u32,
    pub num_fb_regions: u32,
    pub fb_region: [FbRegion; FB_REGION_MAX],
    pub pdi_valid: bool,
    pub pdi: u64,
    pub sriov_bar_size: [u64; 3],
    pub sriov_max_gfid: u32,
    pub engine_caps: [u32; ENGINE_CAPS_WORDS],
    pub fb_length: u64,
    pub gpu_name: [u8; 64],
    pub gpu_short_name: [u8; 64],
    pub branding: u64,
    pub misc_features: u64,
    pub power_features: u64,
    /// `NvU16` in NVIDIA's struct: the low 16 bits of the key's value.
    pub rtd3_gc6_total_board_power: u16,
    pub rtd3_gc6_perst_delay: u16,
    pub bar1_pde_base: u64,
    pub bar2_pde_base: u64,
    pub vbios_valid: bool,
    pub vbios_sub_vendor: u32,
    pub vbios_sub_device: u32,
    pub vbios_revision: u32,
    pub vbios_oem_revision: u32,
    pub internal_client: u32,
    pub internal_device: u32,
    pub internal_subdevice: u32,
    pub ecid: [u64; 2],
    pub non_wpr_heap_offset: u64,
    pub frts_offset: u64,
    /// `NvU8` in NVIDIA's struct.
    pub chip_sub_rev: u8,
    pub emulation_rev1: u32,
    /// `pGpu->vmmuSegmentSize`: not cleared by the decoder.
    pub vmmu_segment_size: u64,
    /// The `rpcSetIpVersion` argument: not cleared by the decoder.
    pub vgx_version: Option<u32>,
}

fn zero(b: &mut [u8]) {
    for d in b.iter_mut() {
        *d = core::hint::black_box(0);
    }
}

impl StaticConfig {
    pub const fn new() -> Self {
        const R: FbRegion = FbRegion {
            base: 0,
            limit: 0,
            reserved: 0,
            performance: 0,
            flags: 0,
            tag: 0,
        };
        Self {
            gid: [0; 256],
            board_id: 0,
            chip_sku: [0; 9],
            chip_sku_mod: [0; 5],
            sku_config_version: 0,
            project: [0; 5],
            project_sku: [0; 5],
            cdp: [0; 6],
            project_sku_mod: [0; 2],
            business_cycle: 0,
            num_fb_regions: 0,
            fb_region: [R; FB_REGION_MAX],
            pdi_valid: false,
            pdi: 0,
            sriov_bar_size: [0; 3],
            sriov_max_gfid: 0,
            engine_caps: [0; ENGINE_CAPS_WORDS],
            fb_length: 0,
            gpu_name: [0; 64],
            gpu_short_name: [0; 64],
            branding: 0,
            misc_features: 0,
            power_features: 0,
            rtd3_gc6_total_board_power: 0,
            rtd3_gc6_perst_delay: 0,
            bar1_pde_base: 0,
            bar2_pde_base: 0,
            vbios_valid: false,
            vbios_sub_vendor: 0,
            vbios_sub_device: 0,
            vbios_revision: 0,
            vbios_oem_revision: 0,
            internal_client: 0,
            internal_device: 0,
            internal_subdevice: 0,
            ecid: [0; 2],
            non_wpr_heap_offset: 0,
            frts_offset: 0,
            chip_sub_rev: 0,
            emulation_rev1: 0,
            vmmu_segment_size: 0,
            vgx_version: None,
        }
    }

    /// `portMemSet(pSCI, 0, sizeof(GspStaticConfigInfo))`, in place: everything but `vmmu_segment_size` and
    /// `vgx_version`.
    pub fn clear(&mut self) {
        zero(&mut self.gid);
        self.board_id = 0;
        zero(&mut self.chip_sku);
        zero(&mut self.chip_sku_mod);
        self.sku_config_version = 0;
        zero(&mut self.project);
        zero(&mut self.project_sku);
        zero(&mut self.cdp);
        zero(&mut self.project_sku_mod);
        self.business_cycle = 0;
        self.num_fb_regions = 0;
        for r in self.fb_region.iter_mut() {
            *r = FbRegion::default();
        }
        self.pdi_valid = false;
        self.pdi = 0;
        self.sriov_bar_size = [0; 3];
        self.sriov_max_gfid = 0;
        self.engine_caps = [0; ENGINE_CAPS_WORDS];
        self.fb_length = 0;
        zero(&mut self.gpu_name);
        zero(&mut self.gpu_short_name);
        self.branding = 0;
        self.misc_features = 0;
        self.power_features = 0;
        self.rtd3_gc6_total_board_power = 0;
        self.rtd3_gc6_perst_delay = 0;
        self.bar1_pde_base = 0;
        self.bar2_pde_base = 0;
        self.vbios_valid = false;
        self.vbios_sub_vendor = 0;
        self.vbios_sub_device = 0;
        self.vbios_revision = 0;
        self.vbios_oem_revision = 0;
        self.internal_client = 0;
        self.internal_device = 0;
        self.internal_subdevice = 0;
        self.ecid = [0; 2];
        self.non_wpr_heap_offset = 0;
        self.frts_offset = 0;
        self.chip_sub_rev = 0;
        self.emulation_rev1 = 0;
    }

    pub const fn branding(&self, bit: u32) -> bool {
        (self.branding >> bit) & 1 != 0
    }
    pub const fn misc(&self, bit: u32) -> bool {
        (self.misc_features >> bit) & 1 != 0
    }
    pub const fn power(&self, bit: u32) -> bool {
        (self.power_features >> bit) & 1 != 0
    }

    /// `gpuGenGidData_FWCLIENT`: the SHA1 GID is the first 16 bytes, and all zeros means GSP-RM did not send one.
    pub fn uuid(&self) -> Option<[u8; 16]> {
        let mut u = [0u8; 16];
        for (d, s) in u.iter_mut().zip(self.gid.iter()) {
            *d = core::hint::black_box(*s);
        }
        if u.iter().all(|&b| b == 0) {
            None
        } else {
            Some(u)
        }
    }

    /// What the kernel side keeps, as the 580 path's `parse_static_info` produces it (same heap rule: the largest
    /// region that is not protected, less its reserved part). `NotFound` without such a region.
    pub fn kernel_info(&self) -> crate::gpu::ga10x_gsp::Result<crate::gpu::ga10x_gsp::StaticInfo> {
        let mut s = crate::gpu::ga10x_gsp::StaticInfo {
            fb_length: self.fb_length,
            bar1_pde: self.bar1_pde_base,
            bar2_pde: self.bar2_pde_base,
            split_vas: self.misc(MISC_IS_SPLIT_VAS_BETWEEN_SERVER_CLIENT_RM),
            client: self.internal_client,
            device: self.internal_device,
            subdevice: self.internal_subdevice,
            engine_caps: self.engine_caps,
            uuid: self.uuid(),
            heap_base: 0,
            heap_limit: 0,
        };
        let regions = (self.num_fb_regions as usize).min(FB_REGION_MAX);
        let mut best = 0u64;
        for r in self.fb_region[..regions].iter() {
            if r.flag(FB_REGION_IS_PROTECTED) || r.limit <= r.base {
                continue;
            }
            let len = r.limit - r.base + 1;
            if len > r.reserved && len - r.reserved > best {
                best = len - r.reserved;
                s.heap_base = r.base;
                s.heap_limit = r.limit - r.reserved;
            }
        }
        if best == 0 {
            return Err(crate::gpu::ga10x_gsp::Error::NotFound);
        }
        Ok(s)
    }
}

impl Default for StaticConfig {
    fn default() -> Self {
        Self::new()
    }
}

/// `NVKV_CASE_ARRAY8`: at most `dst.len()` bytes, copied over the start of `dst`.
fn case_array8(dst: &mut [u8], idx: u64, v: &crate::gpu::nvkv::Value<'_>) -> bool {
    let src = v.bytes();
    if idx != 0 || v.count as usize > dst.len() || v.ty != crate::gpu::nvkv::VALUE_TYPE_U8 {
        return false;
    }
    for (d, s) in dst.iter_mut().zip(src.iter()) {
        *d = core::hint::black_box(*s);
    }
    true
}

/// `NVKV_CASE_STRING8`: `portStringCopy(dst, sizeof(dst), value, count)`, which copies up to the first NUL (or
/// `count - 1` bytes), truncated to `dst.len() - 1`, and writes one NUL after it; the rest of `dst` is kept.
fn case_string8(dst: &mut [u8], idx: u64, v: &crate::gpu::nvkv::Value<'_>) -> bool {
    if idx != 0 || v.count < 1 || v.ty != crate::gpu::nvkv::VALUE_TYPE_U8 {
        return false;
    }
    let src = v.bytes();
    // `srcLen = strnlen(src, count)`, then `count - 1` when no NUL was found (count >= 1, and the decoder hands
    // over `count` bytes).
    let len = src
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(src.len().saturating_sub(1));
    let n = dst.len().min(len + 1);
    let Some(last) = n.checked_sub(1) else {
        return true;
    };
    for (d, s) in dst[..last].iter_mut().zip(src.iter()) {
        *d = core::hint::black_box(*s);
    }
    dst[last] = 0;
    true
}

/// `_kgspStaticInfoKeyHandler`: false where NVIDIA's handler `continue`s out of its switch (a value of the wrong
/// type, count or index), which ends decoding with `NV_ERR_INVALID_ARGUMENT`. Unknown keys are ignored.
fn static_info_key(
    s: &mut StaticConfig,
    idx: u64,
    key: u64,
    v: &crate::gpu::nvkv::Value<'_>,
) -> bool {
    use crate::gpu::nvkv::{VALUE_TYPE_U32 as U32, VALUE_TYPE_U64 as U64};
    // _NVKV_VALIDATE_SINGLE_VALUE / _NVKV_VALIDATE_INDEXED_VALUE
    let single = |ty: u32| if idx == 0 { v.single(ty) } else { None };
    let regions = u64::from(s.num_fb_regions);
    let indexed = |ty: u32| if idx < regions { v.single(ty) } else { None };
    let i = idx as usize;
    macro_rules! var {
        ($ty:expr, $dst:expr) => {
            match single($ty) {
                Some(x) => {
                    $dst = x as _;
                    true
                }
                None => false,
            }
        };
    }
    macro_rules! region {
        ($ty:expr, $field:ident) => {
            match indexed($ty) {
                Some(x) => {
                    s.fb_region[i].$field = x as _;
                    true
                }
                None => false,
            }
        };
    }
    match key {
        SC_GPU_NAME_STRING => case_string8(&mut s.gpu_name, idx, v),
        SC_GPU_SHORT_NAME_STRING => case_string8(&mut s.gpu_short_name, idx, v),
        SC_GPU_GID_SHA1 => case_array8(&mut s.gid, idx, v),
        SC_SKU_BOARD_ID => var!(U32, s.board_id),
        SC_SKU_CONFIG_VERSION => var!(U32, s.sku_config_version),
        SC_SKU_BUSINESS_CYCLE => var!(U32, s.business_cycle),
        SC_CHIP_SUB_REV => var!(U32, s.chip_sub_rev),
        SC_EMULATION_REV1 => var!(U32, s.emulation_rev1),
        SC_CHIP_SKU => case_array8(&mut s.chip_sku, idx, v),
        SC_CHIP_SKU_MODIFIER => case_array8(&mut s.chip_sku_mod, idx, v),
        SC_PROJECT => case_array8(&mut s.project, idx, v),
        SC_PROJECT_SKU => case_array8(&mut s.project_sku, idx, v),
        SC_PROJECT_SKU_MODIFIER => case_array8(&mut s.project_sku_mod, idx, v),
        SC_CDP => case_array8(&mut s.cdp, idx, v),
        SC_INTERNAL_CLIENT_HANDLE => var!(U32, s.internal_client),
        SC_INTERNAL_DEVICE_HANDLE => var!(U32, s.internal_device),
        SC_INTERNAL_SUBDEVICE_HANDLE => var!(U32, s.internal_subdevice),
        // NVKV_CASE_MAX
        SC_FB_REGION_COUNT => match single(U32) {
            Some(n) if n <= FB_REGION_MAX as u64 => {
                s.num_fb_regions = n as u32;
                true
            }
            _ => false,
        },
        SC_FB_REGION_BASE => region!(U64, base),
        SC_FB_REGION_LIMIT => region!(U64, limit),
        SC_FB_REGION_RESERVED => region!(U64, reserved),
        SC_FB_REGION_PERFORMANCE => region!(U32, performance),
        SC_FB_REGION_TAG => region!(U32, tag),
        SC_GC6_RTD3_TOTAL_BOARD_POWER => var!(U32, s.rtd3_gc6_total_board_power),
        SC_GC6_RTD3_PERST_DELAY => var!(U32, s.rtd3_gc6_perst_delay),
        SC_FB_LENGTH => var!(U64, s.fb_length),
        SC_SRIOV_MAX_GFID => var!(U32, s.sriov_max_gfid),
        SC_SRIOV_BAR0_SIZE => var!(U64, s.sriov_bar_size[0]),
        SC_SRIOV_BAR1_SIZE => var!(U64, s.sriov_bar_size[1]),
        SC_SRIOV_BAR2_SIZE => var!(U64, s.sriov_bar_size[2]),
        SC_BAR1_PDE_BASE => var!(U64, s.bar1_pde_base),
        SC_BAR2_PDE_BASE => var!(U64, s.bar2_pde_base),
        // NVKV_CASE_ARRAY64
        SC_ECID_INFO => {
            if idx != 0 || v.count as usize > s.ecid.len() || v.ty != U64 {
                return false;
            }
            for (n, d) in s.ecid.iter_mut().take(v.count as usize).enumerate() {
                *d = v.get(n as u32).unwrap_or(0);
            }
            true
        }
        SC_VMMU_SEGMENT_SIZE => var!(U64, s.vmmu_segment_size),
        SC_PDI => {
            var!(U64, s.pdi) && {
                s.pdi_valid = true;
                true
            }
        }
        SC_VBIOS_SUB_VENDOR => {
            var!(U32, s.vbios_sub_vendor) && {
                s.vbios_valid = true;
                true
            }
        }
        SC_VBIOS_SUB_DEVICE => {
            var!(U32, s.vbios_sub_device) && {
                s.vbios_valid = true;
                true
            }
        }
        SC_VBIOS_REVISION => {
            var!(U32, s.vbios_revision) && {
                s.vbios_valid = true;
                true
            }
        }
        SC_VBIOS_OEM_REVISION => {
            var!(U32, s.vbios_oem_revision) && {
                s.vbios_valid = true;
                true
            }
        }
        SC_WPR_LAYOUT_NON_WPR_HEAP_OFFSET => var!(U64, s.non_wpr_heap_offset),
        SC_WPR_LAYOUT_FRTS_OFFSET => var!(U64, s.frts_offset),
        SC_BRANDING => var!(U64, s.branding),
        SC_POWER_FEATURES => var!(U64, s.power_features),
        SC_MISC_FEATURES => var!(U64, s.misc_features),
        // NVKV_CASE_IDX_LOCAL
        SC_FB_REGION_FLAGS => region!(U32, flags),
        // gpuGetRmEngineTypeCapsFromGMCEngineIdMasks(engineCaps, values, keyIndex, valueCount)
        SC_ENGINE_MASK => {
            if v.ty != U64 {
                return false;
            }
            for n in 0..v.count {
                let mask = v.get(n).unwrap_or(0);
                if mask == 0 {
                    continue;
                }
                let ty = (idx as u32).wrapping_add(n);
                for j in 0..64u32 {
                    if (mask >> j) & 1 == 0 {
                        continue;
                    }
                    if let Some(rm) = rm_engine_type(ty, j) {
                        s.engine_caps[(rm / 32) as usize] |= 1 << (rm % 32);
                    }
                }
            }
            true
        }
        SC_VGX_VERSION => match single(U32) {
            Some(x) => {
                s.vgx_version = Some(x as u32);
                true
            }
            None => false,
        },
        _ => true,
    }
}

/// `_kgspDecodeGspStaticInfo(pGpu, kv, words)`: clears `s` (see `StaticConfig::clear`) and decodes `words` words of
/// `kv` into it. Returns NVIDIA's status: the `nvkvDecode` error, or `NV_ERR_INVALID_ARGUMENT` once a key is
/// refused (decoding stops there; what came before it stays set).
pub fn decode_static_info(kv: &[u8], words: u32, s: &mut StaticConfig) -> u32 {
    s.clear();
    let mut refused = false;
    let r = crate::gpu::nvkv::decode(kv, words, |idx, key, v| {
        let ok = static_info_key(s, idx, key, v);
        refused |= !ok;
        ok
    });
    if refused {
        NV_ERR_INVALID_ARGUMENT
    } else {
        match r {
            Ok(()) => NV_OK,
            Err(e) => e.nv_status(),
        }
    }
}

#[cfg(test)]
#[path = "ga10x_gsp620_init_vectors.rs"]
mod vectors;

#[cfg(test)]
#[path = "ga10x_gsp620_init_tests.rs"]
mod tests;
