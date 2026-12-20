# Monitor plugin: agent tools

Live readings of this computer: CPU, memory, GPU, temperatures, fans,
disks, network, battery and processes. Use them whenever the user asks how
the computer is doing, or why it is **slow, hot, loud, laggy, out of
memory or draining the battery** ("why is my PC slow?", "why is my
laptop so hot?", "what is using the GPU?", "close that frozen program"),
in any language.

- `monitor_status`: the summary. `{"action":"monitor_status","params":{}}`
  returns CPU use and clock, memory and swap, GPU use and video memory,
  temperatures (cpu, gpu, storage, battery, hottest sensor), fans,
  battery, `top_cpu`, `top_memory`, `gpu_heavy_or_local_ai` and
  `findings` (plain observations already worked out). `detail`: `temps`
  (every sensor and core), `disks` (space and I/O), `network` (rates per
  interface) or `all`.
- `monitor_processes`: `{"action":"monitor_processes","params":{"sort":"mem","limit":10}}`.
  `sort`: cpu (default), mem, gpu, name, pid; `query` filters by name,
  command, user or pid.
- `monitor_kill`: `{"action":"monitor_kill","params":{"pid":4242}}` or
  `{"name":"firefox"}`; `signal` is `term` (default: the program is asked
  to quit and can save) or `kill` (forced, only after `term` did not work).
  It does not end anything by itself: the user confirms on screen. Tell
  them in one short sentence that they need to confirm. With
  `ambiguous: true` ask which of the `candidates` they mean.

## "Why is the PC slow / hot?"

1. Call `monitor_status` first; never guess.
2. Lead with `findings`, then the one or two processes that explain them
   (name, what it is, its CPU or memory). A process's `cpu_pct` is a share
   of one core: 400 means four cores fully busy.
3. Typical causes, in order: a process using a lot of CPU (a build, a
   browser tab, an indexer); memory nearly full with swap in use (things
   get slow because the disk stands in for RAM); a hot CPU whose clock
   drops under load (throttling: dust, a blocked vent, a soft surface, a
   hot room); the GPU busy or its memory full.
4. **Local AI models** (`local_ai` on a process: ollama, llama.cpp,
   ComfyUI, whisper, a TTS server, a Python model server) are often the
   reason a machine is hot or the GPU is full even when idle, because a
   loaded model keeps its video memory. Say which one and how much it
   holds.
5. Suggest what the user can do: close or quit the program, wait for a
   build to finish, unload a model. Offer to end a process only when it is
   clearly stuck or the user asks; prefer `term`.
6. Answer in a few sentences with the numbers that matter (°C, %, GB).
   No tables unless the user asks for the list.

Never try to end LiteAura itself, the session, system services or other
users' processes: the tool refuses them (`cannot_end` in a row says why).
