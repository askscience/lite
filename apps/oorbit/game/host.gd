## The game's side of the link to `lite-oorbit`, the program that holds the
## planet and starts this engine (in LiteAura: the page bridge). Every call out
## of the game goes through here. Without the program (the editor, a run by
## hand) the link is absent and `available` is false.
##
## The link is a Unix socket whose path comes in OORBIT_SOCKET. Each message is
## one line of JSON: `{"id", "path", "body"}` out, `{"id", "reply"}` back, and
## `{"context": {...}}` whenever the desktop's language or theme changes (and
## first of all, before any reply).
class_name Host
extends RefCounted

signal context_changed(context: Dictionary)
## The window went on screen (true) or off screen (false).
signal visibility_changed(on_screen: bool)

## How long to wait for the first context line, in milliseconds.
const HELLO_MS := 3000

var available := false
## Preview and measuring switches (`stats`, `look=whale`, `hour=21`), from
## OORBIT_QUERY: LiteAura's address query.
var query := OS.get_environment("OORBIT_QUERY")

var _peer: StreamPeerUDS
var _in := PackedByteArray()
var _next_id := 1
var _waiting := {}
var _context := {}
var _on_screen := true
## Long replies being read on another thread, in the order they came.
var _reading: Array[Dictionary] = []


func _init() -> void:
	var path := OS.get_environment("OORBIT_SOCKET")
	if path == "":
		return
	_peer = StreamPeerUDS.new()
	if _peer.connect_to_host(path) != OK:
		return
	var until := Time.get_ticks_msec() + HELLO_MS
	while _context.is_empty() and Time.get_ticks_msec() < until:
		_read()
		OS.delay_msec(1)
	available = not _context.is_empty()


## The desktop's context: `locale`, `mode` (`light` or `dark`), `prefs` (what
## the player chose, by key), `strings` (the window's own words).
func context() -> Dictionary:
	return _context


## Called every frame: hand out the replies that came.
func poll() -> void:
	if not available:
		return
	_read()
	while not _reading.is_empty() and WorkerThreadPool.is_task_completed(_reading[0]["task"]):
		var ready: Dictionary = _reading.pop_front()
		WorkerThreadPool.wait_for_task_completion(ready["task"])
		_deliver(ready["value"])
	var on_screen := DisplayServer.window_can_draw()
	if on_screen != _on_screen:
		_on_screen = on_screen
		visibility_changed.emit(on_screen)


## GET a route (`path` as LiteAura's under `/api/oorbit/`). `done` receives the
## parsed reply, or `{ "success": false, "error": ... }`.
func get_json(path: String, done: Callable) -> void:
	_send(path, null, done)


## POST `body` as JSON to a route; `done` as for `get_json`.
func post_json(path: String, body: Variant, done: Callable) -> void:
	_send(path, body, done)


## What the player chose under `key`, or `fallback`.
func pref(key: String, fallback: String) -> String:
	var value := str(_context.get("prefs", {}).get(key, ""))
	return fallback if value == "" else value


func set_pref(key: String, value: String) -> void:
	if not available:
		return
	(_context.get_or_add("prefs", {}) as Dictionary)[key] = value
	_send("pref", {"key": key, "value": value}, func(_reply: Dictionary): pass)


func _send(path: String, body: Variant, done: Callable) -> void:
	if not available:
		done.call({"success": false, "error": "no host"})
		return
	var id := _next_id
	_next_id += 1
	_waiting[id] = done
	var line := JSON.stringify({"id": id, "path": path, "body": body}) + "\n"
	_peer.put_data(line.to_utf8_buffer())


func _read() -> void:
	_peer.poll()
	var status := _peer.get_status()
	if status == StreamPeerSocket.STATUS_ERROR or status == StreamPeerSocket.STATUS_NONE:
		available = false
		return
	var ready := _peer.get_available_bytes()
	if ready <= 0:
		return
	var got := _peer.get_partial_data(ready)
	if got[0] != OK:
		return
	var from := _in.size()
	_in.append_array(got[1])
	# Whole lines only; a long reply comes in pieces.
	var start := 0
	var end := _in.find(10, from)
	while end >= 0:
		_line(_in.slice(start, end))
		start = end + 1
		end = _in.find(10, start)
	if start > 0:
		_in = _in.slice(start)


## Reading the whole planet takes longer than a frame has on a slow computer:
## a line that long is read on another thread.
const LONG := 16384


func _line(line: PackedByteArray) -> void:
	if line.size() < LONG and _reading.is_empty():
		_deliver(JSON.parse_string(line.get_string_from_utf8()))
		return
	var job := {"value": null}
	job["task"] = WorkerThreadPool.add_task(func(): job["value"] = JSON.parse_string(line.get_string_from_utf8()))
	_reading.append(job)


func _deliver(value: Variant) -> void:
	if not value is Dictionary:
		return
	if value.has("context"):
		_context = value["context"]
		context_changed.emit(_context)
		return
	var id := int(value.get("id", 0))
	var done = _waiting.get(id)
	_waiting.erase(id)
	if done is Callable:
		var reply = value.get("reply")
		(done as Callable).call(reply if reply is Dictionary else {"success": false, "error": "no reply"})
