# R620 private controls on the GA10x/AD10x path (GSP-RM 580.178.04 firmware, 620.73.04 userspace)

Status 2026-12-02. Target: RTX 4060 Laptop (AD107, 0000:01:00.0). After `r620_compat` (GET_INFO_V2,
GET_NAME_STRING), `nvidia-smi` names the GPU, but these controls still fail. The table below lists the
sizes; `[T]` marks the stock-620 capture `captures/golden/controls.tsv`.

| cmd | identity | 580 size | 620 size | status from GSP-RM 580 |
|---|---|---|---|---|
| 0x2080852e | THERMAL (legacy non-priv 0x85) idx 0x2e, NVML `cDeviceFanCoolerGetInfo` | 528 | 1432 [T] | 0x1f |
| 0x2080a612 | PMGR (0xa6) `PWR_MONITOR_GET_INFO` | 11680 | 54352 [T] | not yet called |
| 0x2080a618 | PMGR (0xa6) `PWR_POLICY_GET_INFO` | 8620 | 20512 [T] | not yet called |
| 0x20810108 | NV2081_BINAPI 0x0108 (`LICENSE_QUERY` in `controls.rs`) | 992 | 1376 [T] | 0x1f |

None of these parameter structs is in NVIDIA's public SDK headers, at either tag. The open kernel RM
forwards them to GSP-RM unchanged, so only the firmware defines their full layouts.

## [A] Static analysis: REA 7.0.0, Ghidra 12.2

- `libnvidia-ml.so.620.73.04` (sha256 1a23a2e3…): the only immediate 0x2080852e is at file offset
  0xc0fa5, inside `FUN_001c0e80` ("cDeviceFanCoolerGetInfo", params size 0x598). Its only resolved
  caller, `FUN_001c4990` ("cDeviceGetCoolerMaskUncached"), zeroes 0x598 bytes and reads the cooler
  mask as a u32 at **+0x0c**.
- `libnvidia-ml.so.580.178.04` (sha256 451ad740…, from the .run with MD5 e12ddd96…): the immediate is
  at 0xb5e2d, inside `FUN_001b5d20`; its caller `FUN_001b8c50` ("cDeviceGetCoolerMaskUncached",
  dmal/common/common_thermal.c:0x5a1) zeroes 0x210 bytes and reads the mask at **+0x08**.
- In NVML, then, the header changed: 4 more bytes before the cooler mask. The per-cooler entries and
  bytes 0x00..0x0b of the 620 header are not determined by NVML; NVML reads no other field.

## Open questions

- The full 580 and 620 layouts of 0x2080852e, 0x2080a612, 0x2080a618 and 0x20810108 have to come from
  the GSP-RM images (`/lib/firmware/nvidia/{580.178.04,620.73.04}/gsp_ga10x.bin`, RISC-V).
- The alternative to translating every changed control: boot GSP-RM 620.73.04 on this path (the 620
  firmware is installed), as stock 620's open module does.
