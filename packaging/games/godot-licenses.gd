## Writes the licences of the engine that runs it: Godot's own, and those of
## everything built into it, as the engine itself lists them.
##
##   godot --headless -s packaging/games/godot-licenses.gd -- OUT_FILE
extends SceneTree


func _init() -> void:
	var out := FileAccess.open(OS.get_cmdline_user_args()[0], FileAccess.WRITE)
	out.store_string("Oorbit runs on Godot Engine %s (https://godotengine.org).\n\n" % Engine.get_version_info()["string"])
	out.store_string(Engine.get_license_text() + "\n\n")
	out.store_string("Godot Engine contains the following third-party components.\n")
	for part in Engine.get_copyright_info():
		out.store_string("\n%s\n" % part["name"])
		for p in part["parts"]:
			out.store_string("  Files: %s\n" % ", ".join(p["files"]))
			for c in p["copyright"]:
				out.store_string("  Copyright: %s\n" % c)
			out.store_string("  License: %s\n" % p["license"])
	var texts := Engine.get_license_info()
	for name in texts:
		out.store_string("\n%s\n%s\n\n%s\n" % ["-".repeat(72), name, texts[name]])
	out.close()
	quit()
