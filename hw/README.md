# lite-hw

What machine Lite runs on, read once from `/proc` and `/sys` (no library,
no root, no `lspci`), and the tier local engines are chosen by. Used by
[lite-voice](../voice/README.md); meant for every local engine (lite-ai's
local models too).

```rust
let m = lite_hw::machine();          // probed once per process
m.tier;                              // Tier::Minimal | Mid | Strong | Gpu
m.cpu_tier();                        // the same without the card
m.cpu.flags.x86_64_v3();             // AVX2 + FMA + F16C
m.ram;                               // bytes
m.best_gpu();                        // a discrete card with 4+ GiB of VRAM
m.gpu_backend();                     // Some(Backend::Cuda | Rocm | Vulkan)
m.summary();                         // "gpu · 8 cores/16 threads AVX2 · 31.2 GiB · AMD Radeon RX 5500/5500M / Pro 5500M 8 GiB"
```

| Module | Reads |
|---|---|
| `cpu` | `/proc/cpuinfo` (model, `flags` or `Features`), `/sys/devices/system/cpu` (physical cores from sibling sets, threads, cpufreq's maximum clock) |
| `gpu` | `/sys/bus/pci/devices` (class 0x03): vendor, device, driver; VRAM from amdgpu's `mem_info_vram_total`, Intel's `lmem_total_bytes` or xe's `tile0/vram0/size`, NVIDIA's `nvidia-smi` when installed; names from amdgpu's `product_name`, `/proc/driver/nvidia`, or a `pci.ids` file |
| `lib` | `/proc/meminfo`, the tier rules |

## Tiers

| Tier | Rule |
|---|---|
| `minimal` | less than 3 GiB of RAM, or two physical cores or fewer without AVX (the Atom N2600 netbook) |
| `mid` | anything between |
| `strong` | 4+ physical cores, x86-64-v3 (or NEON with dot product), 8+ GiB |
| `gpu` | at least mid, 8+ GiB, and a discrete card with its driver and 4+ GiB of VRAM (NVIDIA with VRAM unknown counts) |

`LITE_HW_TIER` forces the tier. `Machine::probe_at(root, false)` reads a
fake root: the tests build the netbook, laptops, desktops with AMD,
NVIDIA and Intel cards, and APUs.

## In lite-ai

`lite_ai::machine` is built on it:

| lite-ai | lite-hw |
|---|---|
| `machine::slow()` (the netbook class: Settings › Assistant offers no local model) | `machine().is_minimal()` (under 3 GiB, or two physical cores or fewer without AVX) |
| `machine::mem_total(root)` | `mem_total(root)` |
| `machine::tier()`, `machine::gpu_backend()` | `machine().tier`, `machine().gpu_backend()` |
| `machine::has_rdna1()`: Strata says "not visible to ROCm" instead of "no card" when KFD does not list a card that is there | `machine().gpus.iter().any(\|g\| g.rdna1)` |

Strata keeps its own KFD probe for what ROCm needs (the device order, the
`gfx` target and its override); Ollama's CUDA check stays the driver's file.
