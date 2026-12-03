//! What CPU-RM tells GSP-RM about the chipset and the ACPI display MUX: `Chipset`, `FHBBusInfo` and
//! `chipsetIDInfo` (`clSyncWithGsp`) and `acpiMethodData.muxMethodData` (`_acpiCacheMethodData`).
//!
//! Chipset: `clInitPcie` scans the GPU's PCI domain (`clStoreBusTopologyCache_IMPL`, chipset_pcie.c), then
//! `clFindFHBAndGetChipsetInfoIndex_IMPL` (chipset.c) looks for an entry of `chipsetInfo[]` (nvcst.h) and the first
//! host bridge, and `Chipset = chipsetInfo[index].chipset` when that returns NV_OK. 580.178.04 and 620.73.04
//! differ in two places, so [`find_chipset`] takes the version: 620 matches a table entry only on a bridge (base
//! class 0x06) and takes a match as the first host bridge only on class 0x0600, where 580 takes any device whose
//! subclass byte is 0; and 620's table has more entries ([`CHIPSET_INFO_620`]).
//!
//! The search here runs in one pass over the scan instead of walking a cached list once per table entry. It gives
//! the same result: the lowest table index any function matches, and for it the first function in scan order.
//! `chipset_ids_tests.rs` replays what `tools/oracle_chipset_ids.py` got from NVIDIA's code, compiled verbatim.
//!
//! Not modelled:
//! - the chipset setup functions (`Intel_29X0_setupFunc` and the like). They set `OBJCL` PDB properties, which
//!   go to GSP-RM as the core-logic flags, not as the IDs here.
//! - the cache across GPUs. Stock searches once, for the first GPU it initialises, and every later GPU reuses
//!   that result; here each GPU searches its own domain. The two differ only when GPUs sit in different PCI
//!   domains.
//! - the DFS scan of 620 (`PDB_PROP_GPU_BUG_5395859_DFS_SCAN_PCIE_BUS`), which is on only for GB20B and GB20C.
//! - a capability list that loops. `getSubsystemFromPCIECapabilities` would follow it forever; this stops after
//!   [`CAP_TTL`] capabilities, as Linux's `__pci_find_next_cap_ttl` does, and leaves the subsystem IDs as they were.

use crate::gpu::ga10x_gsp::{rd32, wr16, wr32, wr8, Result};
use crate::gpu::ga10x_gsp620_init::{acpi_580, BusInfo, MuxElement, MuxRow};

#[path = "chipset_info_generated.rs"]
mod generated;
pub use generated::{CHIPSET_INFO_580, CHIPSET_INFO_620};

pub const NV_OK: u32 = 0;
pub const NV_ERR_GENERIC: u32 = 0xffff;
pub const NV_ERR_INVALID_ARGUMENT: u32 = 0x1f;
pub const NV_ERR_NOT_SUPPORTED: u32 = 0x56;

// nvpcie.h and g_chipset_nvoc.h
const PCI_MAX_BUSES: u16 = 256;
const PCI_MAX_DEVICES: u8 = 32;
const PCI_MAX_FUNCTION: u8 = 8;
const PCI_HEADER_TYPE0_REVISION_ID: u32 = 0x08;
const PCI_COMMON_CLASS_SUBCLASS: u32 = 0x0a;
const PCI_HEADER_TYPE0_SUBCLASS: u32 = 0x0a;
const PCI_HEADER_TYPE0_BASECLASS: u32 = 0x0b;
const PCI_HEADER_TYPE: u32 = 0x0e;
const PCI_MULTIFUNCTION: u8 = 0x80;
const PCI_COMMON_SUBSYSTEM_VENDOR_ID: u32 = 0x2c;
const PCI_COMMON_SUBSYSTEM_ID: u32 = 0x2e;
const PCI_CAPABILITY_LIST: u32 = 0x34;
const CAP_ID_MASK: u32 = 0xff;
const CAP_ID_SUBSYSTEM_ID: u32 = 0x0d;
const PCI_CLASS_BRIDGE_DEV: u16 = 0x06;
const PCI_SUBCLASS_BR_HOST: u16 = 0x00;
const PCI_COMMON_CLASS_SUBBASECLASS_HOST: u16 = 0x0600;
const PCI_COMMON_CLASS_SUBBASECLASS_P2P: u16 = 0x0604;
const PCI_COMMON_CLASS_SUBBASECLASS_3DCTRL: u16 = 0x0302;
const PCI_INVALID_ID: u16 = 0xffff;

/// The most capabilities followed when looking for the Subsystem ID capability.
pub const CAP_TTL: u32 = 48;

/// Which CPU-RM's search to reproduce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rm {
    R580,
    R620,
}

impl Rm {
    /// `chipsetInfo[]` up to and including the `{0, 0, CS_UNKNOWN}` terminator.
    pub fn table(self) -> &'static [(u16, u16, u32)] {
        match self {
            Rm::R580 => &CHIPSET_INFO_580,
            Rm::R620 => &CHIPSET_INFO_620,
        }
    }
}

/// PCI config space as the OS layer gives it to RM: `osPciInitHandle` and `osPciRead{Byte,Word,Dword}`.
pub trait PciConfig {
    /// `(vendor, device)` of a function the OS knows, None if it has none at that address.
    fn probe(&mut self, domain: u32, bus: u8, device: u8, func: u8) -> Option<(u16, u16)>;
    fn read8(&mut self, domain: u32, bus: u8, device: u8, func: u8, offset: u32) -> u8;
    fn read16(&mut self, domain: u32, bus: u8, device: u8, func: u8, offset: u32) -> u16;
    fn read32(&mut self, domain: u32, bus: u8, device: u8, func: u8, offset: u32) -> u32;
}

/// One `BUSTOPOLOGYINFO` (the fields the search reads).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TopologyEntry {
    pub domain: u32,
    pub bus: u8,
    pub device: u8,
    pub func: u8,
    /// `pciSubBaseClass`: the class/subclass word at 0x0a.
    pub class: u16,
    pub bus_info: BusInfo,
}

/// `PCI_IS_VENDORID_VALID`.
fn vendor_valid(id: u16) -> bool {
    id != 0 && id != 0xffff
}

/// `clStoreBusTopologyCache_IMPL` without the DFS scan: every function of `domain` in bus, device, function
/// order, as `visit` calls. The secondary bus number the cache also records for bridges is not read; nothing
/// here uses it.
pub fn scan_topology<C: PciConfig>(
    cfg: &mut C,
    domain: u32,
    mut visit: impl FnMut(&TopologyEntry),
) {
    for bus in 0..PCI_MAX_BUSES {
        let bus = bus as u8;
        for device in 0..PCI_MAX_DEVICES {
            for func in 0..PCI_MAX_FUNCTION {
                let Some((vendor_id, device_id)) = cfg.probe(domain, bus, device, func) else {
                    if func == 0 {
                        break;
                    }
                    continue;
                };
                if !vendor_valid(vendor_id) {
                    break;
                }
                let class = cfg.read16(domain, bus, device, func, PCI_COMMON_CLASS_SUBCLASS);
                let subvendor_id =
                    cfg.read16(domain, bus, device, func, PCI_COMMON_SUBSYSTEM_VENDOR_ID);
                let subdevice_id = cfg.read16(domain, bus, device, func, PCI_COMMON_SUBSYSTEM_ID);
                let revision_id =
                    cfg.read8(domain, bus, device, func, PCI_HEADER_TYPE0_REVISION_ID);
                visit(&TopologyEntry {
                    domain,
                    bus,
                    device,
                    func,
                    class,
                    bus_info: BusInfo {
                        device_id,
                        vendor_id,
                        subdevice_id,
                        subvendor_id,
                        revision_id,
                    },
                });
                if func == 0
                    && cfg.read8(domain, bus, device, func, PCI_HEADER_TYPE) & PCI_MULTIFUNCTION
                        == 0
                {
                    break;
                }
            }
        }
    }
}

/// `getSubsystemFromPCIECapabilities`: the IDs in the function's Subsystem ID capability, if it has one.
fn subsystem_from_caps<C: PciConfig>(cfg: &mut C, e: &TopologyEntry, id: &mut BusInfo) {
    let (d, b, s, f) = (e.domain, e.bus, e.device, e.func);
    let mut next = u32::from(cfg.read8(d, b, s, f, PCI_CAPABILITY_LIST));
    if next == 0 {
        return;
    }
    let mut ptr;
    let mut cap;
    let mut followed = 0;
    loop {
        ptr = next;
        cap = cfg.read32(d, b, s, f, ptr);
        next = (cap >> 8) & 0xff;
        followed += 1;
        if next == 0 || cap & CAP_ID_MASK == CAP_ID_SUBSYSTEM_ID {
            break;
        }
        if followed >= CAP_TTL {
            return;
        }
    }
    if cap & CAP_ID_MASK == CAP_ID_SUBSYSTEM_ID {
        id.subvendor_id = cfg.read16(d, b, s, f, ptr + 4);
        id.subdevice_id = cfg.read16(d, b, s, f, ptr + 6);
    }
}

/// What `clInitPcie` leaves in `OBJCL` for `clSyncWithGsp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChipsetIds {
    /// `clFindFHBAndGetChipsetInfoIndex`'s status: NV_OK, or NV_ERR_NOT_SUPPORTED when there is no host bridge,
    /// P2P bridge or 3D controller to call the first host bridge.
    pub status: u32,
    /// `*pChipsetInfoIndex`: the matching `chipsetInfo[]` entry, or the terminator's index.
    pub index: u16,
    /// `Chipset`: `chipsetInfo[index].chipset` on NV_OK, else 0.
    pub chipset: u32,
    /// `FHBBusInfo`.
    pub fhb: BusInfo,
    /// `chipsetIDInfo`. Its `revisionID` is never written, so it stays 0.
    pub chipset_id: BusInfo,
}

impl ChipsetIds {
    /// `OBJCL` as constructed (zeroed), for when no search ran.
    pub const fn zeroed() -> Self {
        Self {
            status: NV_OK,
            index: 0,
            chipset: 0,
            fhb: BusInfo {
                device_id: 0,
                vendor_id: 0,
                subdevice_id: 0,
                subvendor_id: 0,
                revision_id: 0,
            },
            chipset_id: BusInfo {
                device_id: 0,
                vendor_id: 0,
                subdevice_id: 0,
                subvendor_id: 0,
                revision_id: 0,
            },
        }
    }
}

fn without_revision(b: BusInfo) -> BusInfo {
    BusInfo {
        revision_id: 0,
        ..b
    }
}

/// `clStoreBusTopologyCache` over `gpu_domain`, then `clFindFHBAndGetChipsetInfoIndex_IMPL` of `rm` and the
/// `Chipset` assignment of `clInitPcie`.
pub fn find_chipset<C: PciConfig>(cfg: &mut C, gpu_domain: u32, rm: Rm) -> ChipsetIds {
    let table = rm.table();
    // `for (i = 0; chipsetInfo[i].vendorID; i++)`: the generated table ends at the first zero vendor ID.
    let terminator = table.len() - 1;
    let mut best: Option<(usize, TopologyEntry)> = None;
    let fallback_classes = [
        PCI_COMMON_CLASS_SUBBASECLASS_HOST,
        PCI_COMMON_CLASS_SUBBASECLASS_P2P,
        PCI_COMMON_CLASS_SUBBASECLASS_3DCTRL,
    ];
    let mut first: [Option<TopologyEntry>; 3] = [None; 3];
    scan_topology(cfg, gpu_domain, |e| {
        let can_match = match rm {
            Rm::R580 => true,
            Rm::R620 => e.class >> 8 == PCI_CLASS_BRIDGE_DEV,
        };
        if can_match {
            let hit = table[..terminator]
                .iter()
                .position(|t| t.0 == e.bus_info.vendor_id && t.1 == e.bus_info.device_id);
            if let Some(i) = hit {
                if best.is_none_or(|(b, _)| i < b) {
                    best = Some((i, *e));
                }
            }
        }
        for (slot, class) in first.iter_mut().zip(fallback_classes) {
            if slot.is_none() && e.class == class {
                *slot = Some(*e);
            }
        }
    });

    let invalid = BusInfo {
        device_id: PCI_INVALID_ID,
        vendor_id: PCI_INVALID_ID,
        subdevice_id: PCI_INVALID_ID,
        subvendor_id: PCI_INVALID_ID,
        revision_id: 0,
    };
    let mut r = ChipsetIds {
        status: NV_OK,
        index: terminator as u16,
        chipset: 0,
        fhb: BusInfo::default(),
        chipset_id: invalid,
    };
    let matched = best.is_some();
    if let Some((i, e)) = best {
        r.index = i as u16;
        let host = match rm {
            Rm::R580 => e.class & 0xff == PCI_SUBCLASS_BR_HOST,
            Rm::R620 => e.class == PCI_COMMON_CLASS_SUBBASECLASS_HOST,
        };
        r.chipset_id = without_revision(e.bus_info);
        if host || (e.bus % 0x40 == 0 && e.device == 0 && e.func == 0) {
            r.fhb = e.bus_info;
            r.chipset = table[i].2;
            return r;
        }
        if r.chipset_id.subvendor_id == 0 {
            subsystem_from_caps(cfg, &e, &mut r.chipset_id);
        }
    }
    let ok = |r: &mut ChipsetIds| r.chipset = table[usize::from(r.index)].2;
    if let Some(e) = first.into_iter().flatten().next() {
        r.fhb = e.bus_info;
        if !matched {
            r.chipset_id = without_revision(e.bus_info);
            if r.chipset_id.subvendor_id == 0 {
                subsystem_from_caps(cfg, &e, &mut r.chipset_id);
            }
        }
        ok(&mut r);
        return r;
    }

    // "FHB/P2P/3DCTRL not found in cached bus topology": look for a host bridge in domain 0.
    for bus in 0..PCI_MAX_BUSES {
        let bus = bus as u8;
        for device in 0..PCI_MAX_DEVICES {
            for func in 0..PCI_MAX_FUNCTION {
                let Some((vendor_id, device_id)) = cfg.probe(0, bus, device, func) else {
                    if func == 0 {
                        break;
                    }
                    continue;
                };
                if !vendor_valid(vendor_id)
                    || u16::from(cfg.read8(0, bus, device, func, PCI_HEADER_TYPE0_BASECLASS))
                        != PCI_CLASS_BRIDGE_DEV
                    || u16::from(cfg.read8(0, bus, device, func, PCI_HEADER_TYPE0_SUBCLASS))
                        != PCI_SUBCLASS_BR_HOST
                {
                    break;
                }
                let found = BusInfo {
                    device_id,
                    vendor_id,
                    subdevice_id: cfg.read16(0, bus, device, func, PCI_COMMON_SUBSYSTEM_ID),
                    subvendor_id: cfg.read16(0, bus, device, func, PCI_COMMON_SUBSYSTEM_VENDOR_ID),
                    revision_id: cfg.read8(0, bus, device, func, PCI_HEADER_TYPE0_REVISION_ID),
                };
                r.fhb = found;
                if !matched {
                    r.chipset_id = without_revision(found);
                }
                ok(&mut r);
                return r;
            }
        }
    }
    r.fhb = invalid;
    r.status = NV_ERR_NOT_SUPPORTED;
    r
}

// ---- ACPI MUX (`_acpiCacheMethodData`, acpi_common.c) ----

/// The two MUX methods `nv_acpi_mux_method` evaluates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MuxMethod {
    /// `MXDM`, the display mux mode.
    Mxdm,
    /// `MXDS`, the display mux state.
    Mxds,
}

/// Rows in each `MUX_METHOD_DATA` table: `NV0073_CTRL_SYSTEM_ACPI_ID_MAP_MAX_DISPLAYS` (gpu_acpi_data.h).
pub const MUX_MAX: usize = 16;

/// The MUX rows `_acpiCacheMethodData` builds from the `_DOD` result: none unless `_DOD` succeeded, else one per
/// ID. `call(acpi_id, method, &mut value)` is `osCallACPI_MXDM`/`MXDS` (Linux: `nv_acpi_mux_method`), called with
/// `value` 0 and returning an NV status. The part ID (`osCallACPI_MXID`) is a stub on Linux: mode 0,
/// NV_ERR_NOT_SUPPORTED. `put(i, row)` receives each row; the return value is `tableLen`.
pub fn mux_rows(
    dod_status: u32,
    dod_ids: &[u32],
    mut call: impl FnMut(u32, MuxMethod, &mut u32) -> u32,
    mut put: impl FnMut(usize, MuxRow),
) -> u32 {
    if dod_status != NV_OK {
        return 0;
    }
    let n = dod_ids.len().min(MUX_MAX);
    for (i, &acpi_id) in dod_ids[..n].iter().enumerate() {
        let mut mode = 0;
        let mode_status = call(acpi_id, MuxMethod::Mxdm, &mut mode);
        let mut state = 0;
        let state_status = call(acpi_id, MuxMethod::Mxds, &mut state);
        put(
            i,
            MuxRow {
                mode: MuxElement {
                    acpi_id,
                    mode,
                    status: mode_status,
                },
                part: MuxElement {
                    acpi_id,
                    mode: 0,
                    status: NV_ERR_NOT_SUPPORTED,
                },
                state: MuxElement {
                    acpi_id,
                    mode: state,
                    status: state_status,
                },
            },
        );
    }
    n as u32
}

// ---- Where the 580 GspSystemInfo holds them (gsp_static_config.h, 580.178.04) ----

/// Offsets in the 580 `GspSystemInfo` (0x3a8 bytes), from `offsetof` on NVIDIA's struct.
pub mod sysinfo_580 {
    pub const CHIPSET: usize = 0x078;
    pub const FHB_BUS_INFO: usize = 0x08a;
    pub const CHIPSET_ID_INFO: usize = 0x094;
    /// `acpiMethodData.muxMethodData`: `tableLen`, then the mode, part and state tables of 16 elements.
    pub const MUX_TABLE_LEN: usize = 0x0f8;
    pub const MUX_MODE: usize = 0x0fc;
    pub const MUX_PART: usize = 0x1bc;
    pub const MUX_STATE: usize = 0x27c;
    /// `MUX_METHOD_DATA_ELEMENT`: acpiId, mode, status.
    pub const MUX_ELEMENT: usize = 12;
    /// `BUSINFO`: deviceID, vendorID, subdeviceID, subvendorID (u16), revisionID (u8), padding.
    pub const BUS_INFO: usize = 10;
}

fn write_bus_info(out: &mut [u8], off: usize, b: &BusInfo) -> Result<()> {
    wr16(out, off, b.device_id)?;
    wr16(out, off + 2, b.vendor_id)?;
    wr16(out, off + 4, b.subdevice_id)?;
    wr16(out, off + 6, b.subvendor_id)?;
    wr8(out, off + 8, b.revision_id)
}

/// `Chipset`, `FHBBusInfo` and `chipsetIDInfo` into the 580 `GspSystemInfo`.
pub fn write_chipset_580(out: &mut [u8], c: &ChipsetIds) -> Result<()> {
    use sysinfo_580 as s;
    wr32(out, s::CHIPSET, c.chipset)?;
    write_bus_info(out, s::FHB_BUS_INFO, &c.fhb)?;
    write_bus_info(out, s::CHIPSET_ID_INFO, &c.chipset_id)
}

/// `muxMethodData` into the 580 `GspSystemInfo`, from the `_DOD` status and IDs already there
/// (`nv_rs_ga10x_fill_acpi_sysinfo`). Returns `tableLen`.
pub fn write_mux_580(
    out: &mut [u8],
    call: impl FnMut(u32, MuxMethod, &mut u32) -> u32,
) -> Result<u32> {
    use sysinfo_580 as s;
    let dod_status = rd32(out, acpi_580::DOD_STATUS)?;
    let n = (rd32(out, acpi_580::DOD_LEN)? as usize / 4).min(acpi_580::DOD_MAX);
    let mut ids = [0u32; acpi_580::DOD_MAX];
    for (i, id) in ids.iter_mut().enumerate().take(n) {
        *id = rd32(out, acpi_580::DOD_IDS + 4 * i)?;
    }
    let mut err = Ok(());
    let len = mux_rows(dod_status, &ids[..n], call, |i, row| {
        for (base, e) in [
            (s::MUX_MODE, row.mode),
            (s::MUX_PART, row.part),
            (s::MUX_STATE, row.state),
        ] {
            let off = base + i * s::MUX_ELEMENT;
            let r = wr32(out, off, e.acpi_id)
                .and_then(|_| wr32(out, off + 4, e.mode))
                .and_then(|_| wr32(out, off + 8, e.status));
            if err.is_ok() {
                err = r;
            }
        }
    });
    err?;
    wr32(out, s::MUX_TABLE_LEN, len)?;
    Ok(len)
}

/// The MUX rows back out of the 580 `GspSystemInfo` (for the 620 mapping). Returns `tableLen`, capped at 16.
pub fn read_mux_580(sysinfo: &[u8], rows: &mut [MuxRow; MUX_MAX]) -> usize {
    use sysinfo_580 as s;
    let r32 = |off: usize| rd32(sysinfo, off).unwrap_or(0);
    let n = (r32(s::MUX_TABLE_LEN) as usize).min(MUX_MAX);
    for (i, row) in rows.iter_mut().enumerate() {
        let el = |base: usize| {
            let off = base + i * s::MUX_ELEMENT;
            MuxElement {
                acpi_id: r32(off),
                mode: r32(off + 4),
                status: r32(off + 8),
            }
        };
        *row = if i < n {
            MuxRow {
                mode: el(s::MUX_MODE),
                part: el(s::MUX_PART),
                state: el(s::MUX_STATE),
            }
        } else {
            MuxRow::default()
        };
    }
    n
}

#[cfg(test)]
#[path = "chipset_ids_vectors.rs"]
mod vectors;

#[cfg(test)]
#[path = "chipset_ids_tests.rs"]
mod tests;
