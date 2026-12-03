# Chipset and ACPI MUX keys: stock 620.73.04 vs our 580→620 mapping (RTX 4060 Laptop)

Date: 2026-12-02. Tool: `tools/r620_platform_inputs.py`.

## Method and evidence category

Stock 620 is not loaded on the laptop (`nvidia_rs` is), and AGENTS.md rules out kprobes on the original driver, so the
GSP_INIT payload of the stock driver was not captured byte for byte. What follows is **[A]/[E]**: NVIDIA's own 620.73.04
code, compiled verbatim, run over this machine's inputs.

- Chipset: `clStoreBusTopologyCache_IMPL` (non-DFS scan), `clFindFHBAndGetChipsetInfoIndex_IMPL`,
  `getSubsystemFromPCIECapabilities`, `chipsetInfo[]` (nvcst.h), and the `clInitPcie` caller logic. Input: the raw PCI
  config header of all 28 functions in domain 0, from sysfs (64 bytes each, unprivileged; every read on this machine's
  path falls inside it).
- ACPI MUX: `_acpiCacheMethodData`, `osCallACPI_MXDM/MXDS` (os.c), `osCallACPI_MXID` (os_stubs.c: always
  `NV_ERR_NOT_SUPPORTED`), `nv_acpi_mux_method` (nv-acpi.c). Inputs from the machine's ACPI tables (`acpidump -b`,
  disassembled with `iasl`; see "ACPI tables" below): `_DOD` = `{ 0x80087330 }`, and no direct child `Device` of
  `\_SB_.PC00.PEG1.PEGP` has that `_ADR`.
- 620 caches the ACPI data in `RmInitAdapter` → `RmInitAcpiMethods` *before* `kgspInitRm`, and
  `_kgspEncodeSystemInfo` emits the MUX rows whenever `acpiMethodData.bValid`. `bSystemHasMux` is never assigned in the
  open source (always false on Linux).

## Result

| Key | Stock 620 (derived) | Ours (`system_info_from_580`) |
|---|---|---|
| `CHIPSET` 0x0030 | 0 (`CS_UNKNOWN`: no `chipsetInfo[]` entry matches any bridge here; no setup function) | 0 |
| `FHB_BUSINFO` 0x1090 | `0x103c8bc280864637` (host bridge 00:00.0, 8086:4637, subsystem 103c:8bc2) | **0** |
| `FHB_BUSINFO_REVISION_ID` 0x0090 | `0x02` | **0** |
| `CHIPSET_BUSINFO` 0x1091 | `0x103c8bc280864637` (same device: fallback path copies the FHB) | **0** |
| `CHIPSET_BUSINFO_REVISION_ID` 0x0091 | 0 (`chipsetIDInfo.revisionID` is never written; `OBJCL` is zeroed at creation) | 0 |
| `ACPI_MUX_TABLE_LEN` 0x0230 | **1** (= number of `_DOD` IDs) | **0** |
| `ACPI_MUX_MODE_*`[0] 0x0240–2 | acpiId `0x80087330`, mode 0, status `0xFFFF` (`NV_ERR_GENERIC`: no child with that `_ADR`) | absent |
| `ACPI_MUX_PART_*`[0] 0x0250–2 | acpiId `0x80087330`, mode 0, status `0x56` (`NV_ERR_NOT_SUPPORTED`, MXID stub) | absent |
| `ACPI_MUX_STATE_*`[0] 0x0260–2 | acpiId `0x80087330`, mode 0, status `0xFFFF` | absent |
| `PLATFORM_FLAGS.SYSTEM_HAS_MUX` | 0 | 0 |

So the chipset *enum* matches (both 0). The two bus-info words and the FHB revision differ, and the MUX table differs
in length (1 vs 0) and content. The 580 path has the same gaps (`ga10x_gsp.rs` writes only `clPdbProperties = 1`;
the C shim never fills `muxMethodData`), and GSP-RM 580 has run on this laptop with them, so they are not fatal to
the 580 firmware. Nothing here says how GSP-RM 620 treats them.

Stock CPU-RM uses the FHB four-part ID for the chipset-specific `PCIePowerControl_<VVVVDDDDddddvvvv>` registry
lookup (`_kbifCreateChipsetPayloadStr`); GSP-RM's use of it is not visible from the open source.

## ACPI tables

- The NVIDIA methods for the dGPU are in an HP SSDT (`SSDT19`, OEM table ID `8BC2`), which holds the NVOP, JT and
  NBCI `_DSM` GUIDs. It defines `\_SB.PC00.PEG1.PEGP._DOD` as a static `Package (1) { 0x80087330 }`, which matches
  the count our live driver logged (`dod=0(n=1)`). It also defines `MXMX`, `MXDS` and `MXM`, but on `PEGP` itself.
  There is no `MXDM` or `MXID` in any table.
- `nv_acpi_mux_method` does not call methods on the GPU node. It walks the node's direct child `Device` objects for
  one whose `_ADR` equals the ACPI ID. The tables define five possible direct children of `PEGP`, all inside
  load-time `If`s: Thunderbolt `TBDU`/`TBDH`/`TBP1`/`TBP3` in `SSDT15` (`_ADR` 0x20000, 0, 0x10000, 0x30000), and
  `PEGB` in `SSDT17` (`_ADR` 0x10000, only when the dGPU vendor variable is Intel). None is present in sysfs, and none
  has `_ADR` 0x80087330. So MXDM and MXDS both end in "Mux device handle not found" → `NV_ERR_GENERIC`. The tool gives
  the same rows with no children and with all five.
- For our fix this means: don't evaluate `PEGP.MXDS` directly. Stock never does, and here it would return 0 with
  status OK instead of `0xFFFF`.

## Core-logic flags and L1SS (not changed)

From the 620 source and the root port's config space (`00:01.0`, 8086:460d, read as root). Category [A].

| Flag / key | Stock 620 on this laptop | Ours |
|---|---|---|
| `CL_FLAGS.IS_CHIPSET_IO_COHERENT` (bit 32) | set: `clConstruct` sets it by default, and only the Tegra setup function clears it | clear |
| `CL_FLAGS.ASPM_L1_UPSTREAM_PORT_SUPPORTED` | clear: root-port link capabilities `0x02726085`, ASPM support (bits 11:10) 0 | clear |
| `CL_FLAGS.PCIE_CONFIG_ACCESSIBLE` (bit 0) | not settled. Linux has no `osGetAcpiTable` (the `os_stubs.c` one returns NOT_SUPPORTED), so `GetMcfgTableFromOS` fails and `clStorePcieConfigSpaceBaseFromMcfg` takes its RSDT/XSDT branch, which was not followed to the end | set |
| `CL_FLAGS.UPSTREAM_LTR_SUPPORTED` (bit 27) | not settled. The root port supports and enables LTR (DevCap2 `0x00bb0bf7`, DevCtl2 `0x0440`), but `clCheckUpstreamLtrSupport` needs `PCIE_CONFIG_ACCESSIBLE` first | clear |
| `CHIPSET_L1SS_ENABLE` | `0x42fdff1f` (the root port's L1SS Control 1 at 0x208) if `PCIE_CONFIG_ACCESSIBLE` holds, else 0: `clPcieReadPortConfigReg` refuses the L1SS range without it | 0 |

Both versions pack the PDB properties in the same order (`clSyncWithGsp`), so the 580 `clPdbProperties` bit numbers
are the 620 `CL_FLAGS` ones. These are left as they are: the flags change how GSP-RM treats sysmem coherence and
link power, and settling `PCIE_CONFIG_ACCESSIBLE` comes first.

## Fix (this commit)

Chipset IDs and MUX rows are now filled the way stock does, in the 580 `GspSystemInfo` the live driver sends and in
the 620 mapping:

- `nv_rs_core::gpu::chipset_ids::find_chipset`: the topology scan and the FHB/chipset search, with the 580 and 620
  rules (they differ: 620 matches a table entry only on a bridge and takes a match as the host bridge only on class
  0x0600) and both `chipsetInfo[]` tables (`chipset_info_generated.rs`).
- `chipset_ids::mux_rows`: one row per `_DOD` ID, MXID status `0x56`. The kernel calls
  `nv_rs_ga10x_acpi_mux_method` (ga10x_adapter.c), which evaluates MXDM/MXDS the way `nv_acpi_mux_method` does:
  on a direct child `Device` of the GPU node whose `_ADR` is the ID, never on `PEGP` itself.
- 580 offsets from `offsetof` on NVIDIA's 580 `GspSystemInfo`: `Chipset` 0x78, `FHBBusInfo` 0x8a, `chipsetIDInfo`
  0x94, `muxMethodData` 0xf8 (mode 0xfc, part 0x1bc, state 0x27c).
- `system_info_from_580` takes a 620-rule search result and reads the MUX rows back from the 580 bytes.
- Evidence: `tools/oracle_chipset_ids.py` compiles NVIDIA's functions from both checkouts and records 15 PCI cases
  (this laptop, q35, root-port and non-bridge table matches, bus 0x40, P2P/3D fallbacks, domain-0 fallback,
  scan rules) and 7 MUX cases in `chipset_ids_vectors.rs`; `chipset_ids_tests.rs` replays them. `make check` runs
  the oracle with `--check`.

For this laptop the live 580 path now sends `FHBBusInfo` and `chipsetIDInfo` 8086:4637 / 103c:8bc2 (FHB revision 2),
`Chipset` 0, and one MUX row `0x80087330` with statuses `0xFFFF` / `0x56` / `0xFFFF`. The driver logs the result as
`ga10x: chipset ids (status, chipset, FHB, chipset; MUX rows) ...`.

### Hardware run (2026-12-02, replacement driver on the laptop)

Category: replacement hardware execution (`nvidia_rs.ko` on the real GPU, not stock). Build of 9daec6a installed with
`./install.sh` (`BUILD_BRIDGES=0`, srcversion `6EDD5B18CE1EA8C715687EE`), GSP booted by the first open from `nvidia-smi`
run through `tools/rmapi_namespace_launcher.py`. The driver logged

```
ga10x: chipset ids (status, chipset, FHB, chipset; MUX rows) 0 103c8bc280864637 103c8bc280864637 1
```

which is the derived value above. GSP-RM 580.178.04 accepted the `GspSystemInfo` with these fields: "GSP-RM up" 0x408 ms
after booter-load, the static info (FB length, heap, BAR1 root, internal handles, `engineCaps[0]`), the BAR1 check and
the GR0/CE2/CE3 runlists matched the previous build's GSP boot earlier the same day, which sent the fields as zero.
`nvidia-smi` read the temperature (31 C) and 8188 MiB. Its `ERR!` fields come from controls this change does not touch:
name and MIG mode from `0x20800102`/`0x20800110` (status `0x1f`; the 620 translation is in PR #3, not in this branch)
and the fan from `0x2080852e` (status `0x1f`, needs GSP-RM 620). This says nothing about how GSP-RM 620 treats the
fields.

Not modelled (documented in `chipset_ids.rs`): the setup functions' flag changes, the cross-GPU cache (stock
searches once, for the first GPU), the GB20B/GB20C DFS scan, and a looping capability list (stopped after 48).

An [O] check of the IDs needs stock 620 loaded (a driver swap, the user's decision): `NV0000_CTRL_CMD_SYSTEM_GET_CHIPSET_INFO`
exposes the FHB and chipset IDs to userspace.
