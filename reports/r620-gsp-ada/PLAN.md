# Booting GSP-RM 620.73.04 on the Ada (AD10x) path: architecture map and plan

Status 2026-12-02. Decision (user): boot GSP-RM 620.73.04 on the GA10x/AD10x path, so 620 userspace talks
to matching firmware with no control translation. Rejected alternative: translating changed private
controls to GSP-RM 580 (`reports/r620-private-controls-rea/`).

Sources: NVIDIA open-gpu-kernel-modules at tags 580.178.04, 620.70.06 and 620.73.04
(`target/ref-ogkm/`). For the GSP protocol, 620.70.06 and 620.73.04 are identical: the only GSP header
difference is `gsp_proxy_reg.h`, +8/-3 lines. The repo's 620.70.06 transport code therefore applies.

## What changes from 580.178.04 to 620.73.04 (all [A]: static reading of NVIDIA's open source)

| Area | 580 (today's working path, `kernel/ga10x_gsp.rs`) | 620.73.04 | Repo status (after M2) |
|---|---|---|---|
| Firmware files | `gsp_ga10x.bin` (GSP-RM incl. ucodes) | `gsp_ga10x.bin` + **`ucodes_ga10x.bin`**, mapped as a radix3 "external bindata" and passed in `GSP_ARGUMENTS_CACHED.bindataArgs` (kernel_gsp.c:7746, :7402) | `bindataArgs` written (M1); loading the file is M4 |
| Bootloader / Booter Load+Unload (AD102) | kernel bindata (extracted to `*-580.bin`) | still kernel bindata (`g_bindata_kgspGetBinArchive{GspRmBoot,BooterLoadUcode,BooterUnloadUcode}_AD102.c`); needs the 620 images | extracted and verified (M0) |
| Message queue element | 580: authTag/aad/checksum/seqNum/elemCount + rpc header | MCTP/NVDM header (+optional enc tag) + nvdmPayloadSize + payload | `ga10x_gsp620.rs` (M1, offline) |
| Init handshake | `GSP_SET_SYSTEM_INFO` (72) + `SET_REGISTRY` (73) RPCs, `GspStaticConfigInfo` struct back | 72/73 **deprecated**; `GMCAPI_CMD_GSP_INIT` carries NVKV-encoded system info + registry; static info comes back NVKV-encoded (kernel_gsp.c `kgspSendInitRpcs_IMPL`, `_kgspEncodeSystemInfo` ~81 keys, `_kgspStaticInfoKeyHandler`) | `nvkv.rs`, `ga10x_gsp620_init.rs` (M2, offline) |
| WPR meta | `padding[2]` | `pagingConfig` u16; heap free-list struct dropped | `set_paging_config` (M1) |
| `GSP_ARGUMENTS_CACHED` / heap | 580 | gsp_init_args.h (73 changed lines), gsp_fw_heap.h (60) | `write_gsp_args`, `fw_heap_size` (M1) |
| CPU sequencer opcodes | rmgspseq.h 580 | 211 changed lines; the sequencer RPC is gone, GSP asks for `EXEC_HS_BINARY` over GMCAPI | params parsed (M2); HS execution is M4 |
| RPC function / event numbers | ..229, events ..0x1024 | 233 functions; events renumbered from 0x1023 (`TRIGGER_BUGCHECK`, `BIND_BAR2`, ...) | to apply (M3) |
| RPC payload structs | g_rpc-structures.h 580 | 2352 changed lines; g_sdk-structures.h 805 | to diff per RPC the Ada path sends (M3) |

## Milestones

Each milestone is offline-verified first (unit tests that use structures and constants taken from the
headers; `validate_all.sh` gate) before any hardware run.

- **M0 Evidence.** Get the 620.73.04 `.run`; extract the 620 AD102 bootloader and booter images with
  `tools/extract_gsp_boot_ucode.py`, and check them against the generated bindata C. Record the list of
  RPCs and internal controls the Ada path sends today.
- **M1 Boot structures.** Add an ABI switch to `nv_rs_core::gpu::ga10x_gsp`: the 620 WPR meta,
  `GSP_ARGUMENTS_CACHED` with bindataArgs, the radix3 for the ucodes, heap sizing, MCTP/NVDM framing.
  Implemented fresh from the 620.73.04 source rather than reusing `gsp_rpc` (its `NV_PGSP_QUEUE_TAIL_0` is
  0x110c80, which is `NV_PGSP_MSGQ_HEAD(0)`).
- **M2 GMCAPI + NVKV.** An NVKV encoder and decoder (`nvkv.h`), `GMCAPI_CMD_GSP_INIT` with every system-info
  key `_kgspEncodeSystemInfo` emits on this platform, and a static-info decoder into the fields the
  kernel side uses.
- **M3 Post-boot RPCs.** The 620 layouts of every RPC and internal control `ga10x*.rs`, `gsp_route.rs`
  and `ga10x_objects.rs` send, plus event renumbering.
- **M4 Hardware, laptop only, staged.** A module parameter selects the firmware ABI (default stays 580,
  so the working setup is untouched). Stages: GSP boot → GSP_INIT response (620 has no INIT_DONE) → static
  info → `nvidia-smi` → CUDA.
  Failure cost: the GPU stays unusable until reboot. A hang during WPR/booter could need a forced
  power-off. Each stage is approved by the user before it runs.

## M0 results (2026-12-02): done

- Package: `NVIDIA-Linux-x86_64-620.73.04.run` (built-in MD5 verified by the extractor). Installed
  `/lib/firmware/nvidia/620.73.04/{gsp,ucodes}_ga10x.bin` are byte-identical to the package's
  `firmware/` copies (sha256 db14c665…, bbd68cb1…).
- `tools/extract_gsp_boot_ucode.py` now handles 620's bindata. Each array is `NvU64[]`, zero-padded to
  8 bytes. Compressed blobs (580 and 620 alike) are raw deflate + gzip trailer (CRC32, ISIZE), and the
  trailer is now verified. The 580 output is still byte-identical to the installed `*-580.bin`. Tests:
  9/9 (`tests/firmware-extract`).
- 620 AD102 images in `target/fw620/ad102/gsp/`: bootloader-620.bin (sha256 65ab2e6b…),
  booter_load-620.bin (ec5bcd11…), booter_unload-620.bin (07450877…), scrubber-620.bin (c397358e…,
  **identical to 580's**). Verified two ways: all 11 image/signature blobs are byte-identical in the
  proprietary object; all 23 PROD/sig blobs are byte-identical to the 620.73.04 git tag's generated
  bindata C.
- `ucodes_ga10x.bin` header: magic 'NVUCODES', version 1, 1223 entries, fingerprint 0x1d258e32fe003951.
  The kernel only maps it (radix3 → `bindataArgs`); pairing with gsp.bin is checked by GSP-RM. A plain
  byte search did not find the fingerprint in `gsp_ga10x.bin`, probably because the image is
  compressed; this is unverified.
- RPC surface of the Ada path today: GSP_RM_ALLOC, GSP_RM_CONTROL, FREE, UNLOADING_GUEST_DRIVER,
  GET_GSP_STATIC_INFO, GSP_SET_SYSTEM_INFO, SET_REGISTRY + 10 events. Payload structs of
  alloc/control/free/unloading/post_event/os_error_log/lockdown/nocat/bridgeless/libos_print are
  **unchanged** in 620. `rpc_rc_triggered_v17_02` changed. `rpc_run_cpu_sequencer_v17_00` is gone: the
  sequencer moved to GMCAPI (`src/kernel/core/gmcapi_impl.c`, M2).

## M1 results (2026-12-02): done, offline only

New pure module `src/nvidia/src/gpu/ga10x_gsp620.rs` (`#![no_std]`, no unsafe; not called by the kernel side yet,
so the 580 path is unchanged). Everything below is [A] static reading of the 620.73.04 source, checked by [E]
compiled-oracle tests:

| Piece | 620.73.04 source | Rust |
|---|---|---|
| Queue shared memory: page table, cmdq 0x40000, statq **0x80000**; 193 PTEs, page table 0x1000 | `_getMsgQueueParams`, `GspMsgQueuesInit` | `QueueLayout` |
| msgq v2 header (32 bytes, version 2.0, entryOff 0x1000, 63 / 127 entries) | `msgqTxCreate`, `msgqRxLink` | `MsgqTxHeader`, `rx_link` (return codes kept) |
| Ring pointers: free-running u32 in `NV_PGSP_QUEUE_HEAD/TAIL(0)` 0x110c00/04 and `NV_PGSP_MSGQ_HEAD/TAIL(0)` 0x110c80/84, with the wrap / zero-register quirks | `msgqTx*`, `msgqRx*`, `gpuGetGspMsgQueueRegisters_TU102` | `TxRing`, `RxRing` |
| Element: MCTP magic, payload size, transport header 0xC0000001, NVDM header (RM_RPC 0x2510DE7E, GMCAPI 0x2610DE7E), nvdmPayloadSize, reserved; 24 bytes; "SEEN" marking | `GspMsgQueueSendCommand`, `GspMsgQueueReceiveStatus` | `frame_element`, `parse_received` |
| `GSP_ARGUMENTS_CACHED` (200 bytes, magic "GSP ", STACK_IN_DMEM, queue geometry, `bindataArgs`) | `kgspPopulateGspRmInitArgs_IMPL` | `write_gsp_args` |
| FW heap AD10x: 7 + 8 + 96 KiB/GB + 96 + **55 (ucode reclaim)** MiB, clamp [37, 265] MiB; 167 MiB on the 8 GiB 4060 (580: 127) | `_kgspCalculateFwHeapSize`, `g_kernel_gsp_nvoc.c` HAL values | `fw_heap_size`, `FbLayout::place_wpr2_with_heap` |
| WPR meta: only change is `pagingConfig` (default 0) at +0xf2, 580's padding | `kgspPopulateWprMeta_TU102` diff 580→620 | `set_paging_config` |
| ucodes radix3: same format as the ELF radix3 (`kgspCreateRadix3` changed only allocation flags) | `kgspCreateRadix3_IMPL` diff | existing `Radix3` |

Verification:
- `tools/oracle_ga10x_gsp620.py` compiles NVIDIA's unmodified 620.73.04 headers (plus verbatim excerpts of
  `message_queue_priv.h` and `bin_data_pvt.h`) and prints 79 offsets/constants. It also compiles NVIDIA's own
  `msgq.c` with `tools/oracle_ga10x_gsp620_msgq.c` and records 20 create cases, 11 link cases and 3,200 ring calls
  (four start points, including across 2^32): return value, register reads, register write, pointer state. The
  Rust replays every call: `ga10x_gsp620_tests.rs`, 14 tests.
- `make check` runs `oracle_ga10x_gsp620.py --check` when `target/ref-ogkm/620.73.04` (or `NV_OGKM_620`) exists,
  else prints SKIP (exit 2); the committed vectors run in `cargo test` everywhere.
- Gate on this laptop: fmt, clippy `-D warnings`, `cargo test --workspace` (1005 passed), `make modules` +
  `check_kernel_module.py` passed. `validate_all.sh` not run here: its `live` step `insmod`s `nvidia_rs.ko`.

Moved to M2: the CPU sequencer (now behind GMCAPI in 620).

## M2 results (2026-12-02): done, offline only

- **NVKV codec done.** `src/nvidia/src/gpu/nvkv.rs` (Encoder mirrors the `nvkv.h` inline helpers and the
  `NVKV_SET_*` macros; `decode` mirrors `nvkv.c`). Oracle: `tools/oracle_nvkv620.py` + `tools/oracle_nvkv620.c`
  compile NVIDIA's `nvkv.c` and `nvkv.h` unmodified (shims only for nvport/nvassert/nvprintf) and record 167
  encoder and 376 decoder cases -> `nvkv_vectors.rs`. 5 tests pass; 4 hand mutations all caught. `--check` is
  in `make check` (exit 2 = SKIP).
- Facts gathered for the next step [A]:
  - `GMCAPI_HEADER` is 40 bytes (ct_assert; the message_queue_priv.h comment saying 32 is stale): command u32,
    size u32, sequence u64, max_response_size/status u32, reserved[5]. Responses set bit 0x01000000 in command.
    GMCAPI messages use NVDM type GMCAPI; `GSP_INIT` = 0x00010001, sync, response buffer 48 KiB.
  - `GSP_INIT` is sent right after `GspStatusQueueInit` in the boot path (kernel_gsp_tu102.c:422). While waiting,
    GSP sends GMCAPI events `EXEC_GENERIC_BOOTLOADER` (0x10002) and `EXEC_HS_BINARY` (0x10003): the old CPU
    sequencer.
  - `_kgspEncodeSystemInfo` (kernel_gsp.c:6027) key order recorded; registry keys via
    `_kgspEncodePackedRegistryKeys` (:5943) walking `PACKED_REGISTRY_TABLE` (same layout as `write_registry`).
  - Open-module builds send `KERNEL_DRIVER_CHANGELIST` = 0 (`NV_BUILDMEISTER_BLD` undefined), name "NVRM",
    version "620.73.04". Default timeouts: VGPU 1800000, graphics 4000000, compute 30000000 us.
- **System-info encoder done.** `encode_system_info` in `src/nvidia/src/gpu/ga10x_gsp620_init.rs` emits
  every key of `_kgspEncodeSystemInfo` in NVIDIA's order, then the registry (`_kgspEncodePackedRegistryKeys`).
  Oracle: `tools/oracle_ga10x_gsp620_init.py` + `.c` compile both functions excerpted verbatim from kernel_gsp.c
  (plus `gmcapiOorArchRmToGmcapi`, BUSINFO and the PACKED_REGISTRY macros, also verbatim) against stand-in RM
  objects, over 74 scenarios: the AD107 laptop (Optimus ACPI, the stock 3-DWORD registry), empty, every
  registry type, name length 255/256, a bad type, all flags, key limits 0/1/5/40/79/80/81, and 60 random.
  5/5 hand mutations caught.
- **GMCAPI framing done** (same file): request header, response matching (`expectedCmd`, ID, and
  `sequence == (NvU32)expectedSeq`), response status/size, event dispatch with the minimum sizes, and
  `GspLoadExecHsBinaryParams` (0x50 bytes). Header offsets, command IDs and statuses are checked against the
  headers through `tools/oracle_ga10x_gsp620.py` FACTS.
- **Static-info decoder done.** `decode_static_info` into `StaticConfig` mirrors `_kgspDecodeGspStaticInfo` /
  `_kgspStaticInfoKeyHandler` (kernel_gsp.c:9236-9400): the NVKV_CASE validation (wrong type, count or index
  stops decoding with `NV_ERR_INVALID_ARGUMENT`, keeping what came before), `portStringCopy` semantics (the
  rest of the field is kept), FB region keys bounded by the current region count, `NvU8`/`NvU16` truncation,
  unknown keys ignored (including `ENGINE_COUNT/ID/FLAGS`, which the handler does not read), and
  `gpuGetRmEngineTypeCapsFromGMCEngineIdMasks` for ENGINE_MASK (RM_ENGINE_TYPE numbering is identical in 580
  and 620, so `engine_caps` keeps its meaning). Oracle: the same tool compiles the handler, the decoder,
  `GspStaticConfigInfo`, `portStringCopy` and the `_NV_ENGINE_MAPPINGS` conversion verbatim, linked with
  NVIDIA's `nvkv.c`, over 134 response streams (a laptop-shaped response, 24 edge cases, one stream per flag
  bit, 80 random well-shaped streams). `NVGMC_SC_*` keys and bitfields are parsed from the headers and the Rust
  constants checked against them. 9/9 hand mutations caught (after adding the per-bit streams).
  `StaticConfig::kernel_info` gives the kernel the same `ga10x_gsp::StaticInfo` the 580 path parses (test:
  the laptop response re-encoded as 580 GspStaticConfigInfo bytes gives an equal result). The UUID is the
  first 16 bytes of `GPU_GID_SHA1`, absent when zero (`gpuGenGidData_FWCLIENT`).
- **Boot handshake findings [A]:** 620 has no `GSP_INIT_DONE` event and no `RUN_CPU_SEQUENCER` handler; the
  `GSP_INIT` response ends the handshake (`kgspSendInitRpcs_IMPL`, decode limit = response size / 8).
  On AD10x only `EXEC_HS_BINARY` is bound (`kgspLoadAndExecuteHsBinary_GA102`,
  kernel_gsp_falcon_ga102.c:311); `EXEC_GENERIC_BOOTLOADER` is bound only for TU10x/GA100. The HS sequence
  (wait for suspend, falcon reset, TRANSCFG, IMEM/DMEM DMA, PKC params, MAILBOX0 = BINARY_NOT_STARTED, BOOTVEC,
  start and wait for halt, `kgspExecuteCoreResume`) is M4 hardware work.
- **580 inputs mapped.** `system_info_from_580` builds the 620 `SystemInfo` from what the 580 path already
  collects: `ga10x_gsp::SystemInfo`, the ACPI and `bIsPrimary` bytes `nv_rs_ga10x_fill_acpi_sysinfo` writes
  (offsets in `acpi_580`; a test checks they are the ones in ga10x_adapter.c) and the registry table. The DBDF
  (`busInfo.nvDomainBusDeviceFunc` in both versions) and core-logic bit 0 (`PCIE_CONFIG_ACCESSIBLE` in both
  `clSyncWithGsp`s) carry over unchanged. Fields the 580 path leaves zero (chipset/FHB IDs, BIF power control,
  L1SS, atomics, display/FSP feature flags, MUX tables) stay zero or absent, so GSP-RM 620 gets the same
  information GSP-RM 580 gets today; filling them like stock is a later parity item.
- Tests: `cargo test -p nv-rs-core --lib ga10x_gsp620_init` 16 passed, nvkv 5, ga10x_gsp620 (M1) 14; whole
  `nv-rs-core` lib 1008 passed. clippy -D warnings and fmt clean; `make -C src/nvidia` (kernel target) builds.
  The three oracles' `--check` are in `make check` (exit 2 = SKIP without the 620 source tree).
- Nothing is wired into the kernel side yet; no hardware was touched.
- **Next (M3):** the 620 layouts of the RPCs and internal controls the Ada path sends after boot
  (`ga10x*.rs`, `gsp_route.rs`, `ga10x_objects.rs`, list in reports/r620-gsp-ada/), and event renumbering.

## Not in scope

- Translating private controls to GSP-RM 580. Shelved; the evidence is kept in
  `reports/r620-private-controls-rea/`.
