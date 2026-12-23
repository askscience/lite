## The window's own parts, which LiteAura's shell draws around the game and a
## Lite window draws itself: Close and Full screen at the start of the top
## bar, moving the window by the bar, resizing it by its edges, F11, and the
## screen's scale.
class_name LiteWindow
extends Control

## Side of a button, their gap, and where the first one starts.
const BUTTON := 30.0
const GAP := 4.0
const LEFT := 8.0
## Where the top bar starts, after the buttons.
const INSET := LEFT + 2.0 * BUTTON + GAP + 8.0
const BAR := 46.0
## How far from an edge a press resizes the window.
const EDGE := 6.0

var _close: Button
var _full: Button
var _over_edge := -1


## `strings` has the buttons' words (`close`, `fullscreen`, `restore`); `top`
## is the game's top bar, which moves the window too.
func setup(game_ui: GameUI) -> void:
	set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
	mouse_filter = Control.MOUSE_FILTER_IGNORE
	# Empty space of the bar's height moves the window, bar or no bar.
	var strip := Control.new()
	strip.set_anchors_and_offsets_preset(Control.PRESET_TOP_WIDE)
	strip.offset_bottom = BAR
	strip.gui_input.connect(_bar_input)
	add_child(strip)
	game_ui.bar_input.connect(_bar_input)
	_close = game_ui.window_button("res://icons/close.svg", BUTTON)
	_close.pressed.connect(func(): get_tree().quit())
	_full = game_ui.window_button("res://icons/expand.svg", BUTTON)
	_full.pressed.connect(toggle_full)
	_close.position = Vector2(LEFT, 8.0)
	_full.position = Vector2(LEFT + BUTTON + GAP, 8.0)
	game_ui.add_child(_close)
	game_ui.add_child(_full)


func apply_strings(strings: Dictionary) -> void:
	_close.tooltip_text = str(strings.get("close", ""))
	_full.tooltip_text = str(strings.get("restore" if _is_full() else "fullscreen", ""))
	_full.set_meta("strings", strings)


static func _is_full() -> bool:
	return DisplayServer.window_get_mode() == DisplayServer.WINDOW_MODE_FULLSCREEN


func toggle_full() -> void:
	var on := not _is_full()
	DisplayServer.window_set_mode(DisplayServer.WINDOW_MODE_FULLSCREEN if on else DisplayServer.WINDOW_MODE_WINDOWED)
	_full.icon = load("res://icons/compress.svg" if on else "res://icons/expand.svg")
	apply_strings.call_deferred(_full.get_meta("strings", {}))


func _bar_input(event: InputEvent) -> void:
	if event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT and event.pressed:
		if event.double_click:
			toggle_full()
		else:
			DisplayServer.window_start_drag()


## The edge or corner under a point, or -1.
func _edge_at(at: Vector2) -> int:
	if _is_full():
		return -1
	var w := at.x < EDGE
	var e := at.x > size.x - EDGE
	var n := at.y < EDGE
	var s := at.y > size.y - EDGE
	if n:
		return DisplayServer.WINDOW_EDGE_TOP_LEFT if w else (DisplayServer.WINDOW_EDGE_TOP_RIGHT if e else DisplayServer.WINDOW_EDGE_TOP)
	if s:
		return DisplayServer.WINDOW_EDGE_BOTTOM_LEFT if w else (DisplayServer.WINDOW_EDGE_BOTTOM_RIGHT if e else DisplayServer.WINDOW_EDGE_BOTTOM)
	return DisplayServer.WINDOW_EDGE_LEFT if w else (DisplayServer.WINDOW_EDGE_RIGHT if e else -1)


const _CURSORS := {
	DisplayServer.WINDOW_EDGE_TOP_LEFT: Input.CURSOR_FDIAGSIZE, DisplayServer.WINDOW_EDGE_BOTTOM_RIGHT: Input.CURSOR_FDIAGSIZE,
	DisplayServer.WINDOW_EDGE_TOP_RIGHT: Input.CURSOR_BDIAGSIZE, DisplayServer.WINDOW_EDGE_BOTTOM_LEFT: Input.CURSOR_BDIAGSIZE,
	DisplayServer.WINDOW_EDGE_TOP: Input.CURSOR_VSIZE, DisplayServer.WINDOW_EDGE_BOTTOM: Input.CURSOR_VSIZE,
	DisplayServer.WINDOW_EDGE_LEFT: Input.CURSOR_HSIZE, DisplayServer.WINDOW_EDGE_RIGHT: Input.CURSOR_HSIZE,
}


func _input(event: InputEvent) -> void:
	if event is InputEventMouseMotion:
		var edge := _edge_at(event.position)
		if edge != _over_edge:
			_over_edge = edge
			Input.set_default_cursor_shape(_CURSORS.get(edge, Input.CURSOR_ARROW))
	elif event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT and event.pressed:
		var edge := _edge_at(event.position)
		if edge >= 0:
			get_viewport().set_input_as_handled()
			DisplayServer.window_start_resize(edge)
	elif event is InputEventKey and event.pressed and not event.echo and event.keycode == KEY_F11:
		get_viewport().set_input_as_handled()
		toggle_full()
