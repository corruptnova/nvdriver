//! Replays `chipset_ids_vectors.rs`: the PCI functions and ACPI nodes `tools/oracle_chipset_ids.py` ran through
//! NVIDIA's code, and what that code made of them.

extern crate std;

use super::vectors::{Bus, Child, Func, MuxRow as VRow, Result as VResult, MUX_CASES, PCI_CASES};
use super::*;
use crate::gpu::ga10x_gsp::SystemInfo;
use crate::gpu::ga10x_gsp620_init::acpi_580;
use std::format;
use std::vec::Vec;

/// `osPciInitHandle`/`osPciRead*` over a case's functions: 256 bytes each, unlisted bytes zero.
struct Model {
    funcs: &'static [Func],
    reads: usize,
}

impl Model {
    fn new(funcs: &'static [Func]) -> Self {
        Self { funcs, reads: 0 }
    }
    fn find(&self, domain: u32, bus: u8, device: u8, func: u8) -> Option<&'static [(u8, u8)]> {
        self.funcs
            .iter()
            .find(|f| (f.0, f.1, f.2, f.3) == (domain, bus, device, func))
            .map(|f| f.4)
    }
    fn byte(&mut self, domain: u32, bus: u8, device: u8, func: u8, offset: u32) -> u8 {
        self.reads += 1;
        let cfg = self
            .find(domain, bus, device, func)
            .expect("read of a function the scan did not find");
        let off = (offset & 0xff) as u8;
        cfg.iter().find(|(o, _)| *o == off).map_or(0, |(_, v)| *v)
    }
}

impl PciConfig for Model {
    fn probe(&mut self, domain: u32, bus: u8, device: u8, func: u8) -> Option<(u16, u16)> {
        self.find(domain, bus, device, func)?;
        Some((
            self.read16(domain, bus, device, func, 0),
            self.read16(domain, bus, device, func, 2),
        ))
    }
    fn read8(&mut self, d: u32, b: u8, s: u8, f: u8, off: u32) -> u8 {
        self.byte(d, b, s, f, off)
    }
    fn read16(&mut self, d: u32, b: u8, s: u8, f: u8, off: u32) -> u16 {
        u16::from(self.byte(d, b, s, f, off)) | u16::from(self.byte(d, b, s, f, off + 1)) << 8
    }
    fn read32(&mut self, d: u32, b: u8, s: u8, f: u8, off: u32) -> u32 {
        u32::from(self.read16(d, b, s, f, off)) | u32::from(self.read16(d, b, s, f, off + 2)) << 16
    }
}

fn bus(b: &BusInfo) -> Bus {
    (
        b.device_id,
        b.vendor_id,
        b.subdevice_id,
        b.subvendor_id,
        b.revision_id,
    )
}

fn check(name: &str, rm: Rm, gpu_domain: u32, funcs: &'static [Func], want: &VResult) {
    let mut topo = Vec::new();
    scan_topology(&mut Model::new(funcs), gpu_domain, |e| {
        let b = &e.bus_info;
        topo.push((
            e.domain,
            e.bus,
            e.device,
            e.func,
            e.class,
            b.vendor_id,
            b.device_id,
            b.subvendor_id,
            b.subdevice_id,
            b.revision_id,
        ));
    });
    assert_eq!(want.topology_status, NV_OK, "{name}");
    assert_eq!(topo, want.topology, "{name} ({rm:?}): topology");

    let got = find_chipset(&mut Model::new(funcs), gpu_domain, rm);
    assert_eq!(
        (
            got.status,
            got.index,
            got.chipset,
            bus(&got.fhb),
            bus(&got.chipset_id)
        ),
        (
            want.find_status,
            want.index,
            want.chipset,
            want.fhb,
            want.chipset_id
        ),
        "{name} ({rm:?}): (status, index, chipset, FHBBusInfo, chipsetIDInfo)"
    );
}

#[test]
fn chipset_search_matches_nvidia_580_and_620() {
    for c in PCI_CASES {
        check(c.name, Rm::R580, c.gpu_domain, c.funcs, &c.r580);
        check(c.name, Rm::R620, c.gpu_domain, c.funcs, &c.r620);
    }
}

#[test]
fn the_versions_differ_where_the_vectors_say() {
    // What reaches GSP-RM (Chipset, FHBBusInfo, chipsetIDInfo); the terminator index differs in every case.
    let differ: Vec<&str> = PCI_CASES
        .iter()
        .filter(|c| {
            (c.r580.chipset, c.r580.fhb, c.r580.chipset_id)
                != (c.r620.chipset, c.r620.fhb, c.r620.chipset_id)
        })
        .map(|c| c.name)
        .collect();
    assert_eq!(
        differ,
        [
            "table ID on a USB controller (bridge class only in 620)",
            "table ID on a display controller (subclass 0: FHB in 580)",
            "620-only table entry",
        ]
    );
}

#[test]
fn tables_end_with_cs_unknown() {
    for t in [&CHIPSET_INFO_580[..], &CHIPSET_INFO_620[..]] {
        assert_eq!(*t.last().unwrap(), (0, 0, 0));
        assert!(t[..t.len() - 1].iter().all(|e| e.0 != 0));
    }
}

/// `nv_acpi_mux_method` over a case's ACPI node: the first direct child whose `_ADR` is the ID, then the method's
/// integer result.
fn mux_method(has_handle: bool, children: &[Child], id: u32, m: MuxMethod, value: &mut u32) -> u32 {
    if !has_handle {
        return NV_ERR_INVALID_ARGUMENT;
    }
    let Some(c) = children.iter().find(|c| c.0 == Some(u64::from(id))) else {
        return NV_ERR_GENERIC;
    };
    match if m == MuxMethod::Mxdm { c.1 } else { c.2 } {
        Some(Some(v)) => {
            *value = v as u32;
            NV_OK
        }
        _ => NV_ERR_GENERIC,
    }
}

fn row(r: &crate::gpu::ga10x_gsp620_init::MuxRow) -> VRow {
    [
        (r.mode.acpi_id, r.mode.mode, r.mode.status),
        (r.part.acpi_id, r.part.mode, r.part.status),
        (r.state.acpi_id, r.state.mode, r.state.status),
    ]
}

#[test]
fn mux_rows_match_nvidia() {
    for c in MUX_CASES {
        let mut rows = Vec::new();
        let n = mux_rows(
            c.dod_status,
            c.dod,
            |id, m, v| mux_method(c.has_handle, c.children, id, m, v),
            |i, r| {
                assert_eq!(i, rows.len());
                rows.push(row(&r));
            },
        );
        assert_eq!(n as usize, rows.len(), "{}", c.name);
        assert_eq!(rows, c.rows, "{}", c.name);
    }
}

#[test]
fn mux_rows_round_trip_through_the_580_sysinfo() {
    let c = MUX_CASES
        .iter()
        .find(|c| c.name.starts_with("matching children"))
        .unwrap();
    let mut b = std::vec![0u8; crate::gpu::ga10x_gsp::SYSTEM_INFO_BYTES];
    b[acpi_580::DOD_STATUS..][..4].copy_from_slice(&c.dod_status.to_le_bytes());
    b[acpi_580::DOD_LEN..][..4].copy_from_slice(&(4 * c.dod.len() as u32).to_le_bytes());
    for (i, id) in c.dod.iter().enumerate() {
        b[acpi_580::DOD_IDS + 4 * i..][..4].copy_from_slice(&id.to_le_bytes());
    }
    let n = write_mux_580(&mut b, |id, m, v| {
        mux_method(c.has_handle, c.children, id, m, v)
    })
    .unwrap();
    assert_eq!(n as usize, c.rows.len());
    // NVIDIA's layout: tableLen at 0xf8, then the three 16-element tables of (acpiId, mode, status).
    assert_eq!(&b[0xf8..0xfc], &(c.rows.len() as u32).to_le_bytes());
    assert_eq!(&b[0xfc..0x100], &c.rows[0][0].0.to_le_bytes());
    assert_eq!(
        &b[0x1bc + 8..0x1bc + 12],
        &NV_ERR_NOT_SUPPORTED.to_le_bytes()
    );
    let mut back = [crate::gpu::ga10x_gsp620_init::MuxRow::default(); MUX_MAX];
    let m = read_mux_580(&b, &mut back);
    assert_eq!(back[..m].iter().map(row).collect::<Vec<_>>(), c.rows);
    assert!(back[m..].iter().all(|r| *r == Default::default()));
}

#[test]
fn chipset_ids_land_at_nvidia_offsets_in_the_580_sysinfo() {
    let c = &PCI_CASES[0];
    let ids = find_chipset(&mut Model::new(c.funcs), c.gpu_domain, Rm::R580);
    let mut b = std::vec![0u8; crate::gpu::ga10x_gsp::SYSTEM_INFO_BYTES];
    // The rest of the struct is written first; the chipset fields must not overlap what it writes.
    crate::gpu::ga10x_gsp::write_system_info(&mut b, &SystemInfo::default()).unwrap();
    let before = b.clone();
    write_chipset_580(&mut b, &ids).unwrap();
    let changed: Vec<usize> = (0..b.len()).filter(|&i| b[i] != before[i]).collect();
    assert!(
        changed
            .iter()
            .all(|&i| (0x78..0x7c).contains(&i) || (0x8a..0x9e).contains(&i)),
        "{changed:x?}"
    );
    // laptop: 8086:4637 rev 2, subsystem 103c:8bc2, as FHB and chipset (chipset revision 0)
    assert_eq!(
        &b[0x8a..0x93],
        &[0x37, 0x46, 0x86, 0x80, 0xc2, 0x8b, 0x3c, 0x10, 0x02]
    );
    assert_eq!(
        &b[0x94..0x9d],
        &[0x37, 0x46, 0x86, 0x80, 0xc2, 0x8b, 0x3c, 0x10, 0x00]
    );
    assert_eq!(&b[0x78..0x7c], &[0; 4]);
}

#[test]
fn a_looping_capability_list_ends() {
    // 00:01.0 matches a table entry, has subvendor 0 and a capability that points at itself.
    static LOOP: &[Func] = &[
        (
            0,
            0,
            0,
            0,
            &[
                (0x00, 0x86),
                (0x01, 0x80),
                (0x02, 0x37),
                (0x03, 0x46),
                (0x0b, 0x06),
            ],
        ),
        (
            0,
            0,
            1,
            0,
            &[
                (0x00, 0x86),
                (0x01, 0x80),
                (0x02, 0xc0),
                (0x03, 0x29),
                (0x0a, 0x04),
                (0x0b, 0x06),
                (0x34, 0x40),
                (0x40, 0x10),
                (0x41, 0x40),
            ],
        ),
    ];
    let mut m = Model::new(LOOP);
    let ids = find_chipset(&mut m, 0, Rm::R620);
    assert_eq!(
        (ids.chipset_id.vendor_id, ids.chipset_id.device_id),
        (0x8086, 0x29c0)
    );
    assert_eq!(
        (ids.chipset_id.subvendor_id, ids.chipset_id.subdevice_id),
        (0, 0)
    );
    assert!(m.reads < 100_000);
}

#[test]
fn the_c_shim_returns_the_statuses_mux_rows_expect() {
    // nv_rs_ga10x_acpi_mux_method stands in for stock nv_acpi_mux_method; the rows above assume its statuses.
    let c = include_str!("../../../../kernel-open/nvidia/ga10x_adapter.c");
    let f = &c[c.find("u32 nv_rs_ga10x_acpi_mux_method(struct nv_rs_pci *pci, u32 acpi_id, u32 which, u32 *inout)\n{").unwrap()..];
    let f = &f[..f.find("\n}\n").unwrap()];
    for want in [
        format!("return {NV_ERR_INVALID_ARGUMENT:#x}u;"),
        format!("return {NV_ERR_GENERIC:#x}u;"),
        format!("return {NV_ERR_NOT_SUPPORTED:#x}u;"),
        "acpi_get_next_object(ACPI_TYPE_DEVICE, dev_handle, handle, &handle)".into(),
        "acpi_evaluate_integer(handle, \"_ADR\", NULL, &device_id)".into(),
        "which ? \"MXDS\" : \"MXDM\"".into(),
        "mux->type != ACPI_TYPE_INTEGER".into(),
    ] {
        assert!(
            f.contains(&want),
            "nv_rs_ga10x_acpi_mux_method no longer has `{want}`"
        );
    }
}
