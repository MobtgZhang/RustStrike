import argparse
import math
from pathlib import Path
import subprocess
import tempfile
import tkinter as tk
from tkinter import filedialog, messagebox, ttk
import tomllib


ROOT = Path(__file__).resolve().parents[1]
EXAMPLE = ROOT / "assets/examples/lock-garden-v1.toml"
TOOLS = ("Inspect", "Solid", "Ramp", "Aqua start", "Amber start")
MATERIALS = {
    "concrete": "#667881", "slate": "#485f79", "copper": "#b36a4a",
    "aqua": "#48cbb8", "amber": "#efb456", "ceramic": "#dad0b9",
    "grate": "#51696a", "lamp": "#f6df92", "brick": "#ac6659",
    "timber": "#997456", "steel": "#8699aa", "asphalt": "#575e6a",
}


class Editor:
    def __init__(self, window, client, path, catalog):
        self.window = window
        self.client = client
        self.catalog = catalog
        self.path = None
        self.saved = ""
        self.transform = None
        self.start = None
        self.job = None
        self.drawing = None
        self.tool = tk.StringVar(value=TOOLS[0])
        self.material = tk.StringVar(value="concrete")
        self.rise = tk.StringVar(value="pos_x")
        self.base = tk.StringVar(value="0.0")
        self.height = tk.StringVar(value="2.0")
        self.status = tk.StringVar()
        self.details = tk.StringVar()
        window.title("RustStrike Arena Editor")
        window.geometry("1150x730")
        window.minsize(890, 500)
        window.protocol("WM_DELETE_WINDOW", self.close)

        toolbar = ttk.Frame(window, padding=(10, 8))
        toolbar.pack(fill="x")
        for label, callback in (
            ("New from example", lambda: self.open(EXAMPLE, template=True)),
            ("Open…", self.choose), ("Save", self.save),
            ("Save as…", lambda: self.save(as_new=True)),
            ("Validate", lambda: self.run("--check-content")),
            ("Vulkan preview", lambda: self.run("--preview")),
            ("Playtest", lambda: self.run(None)),
        ):
            ttk.Button(toolbar, text=label, command=callback).pack(side="left", padx=(0, 6))

        controls = ttk.Frame(window, padding=(10, 0, 10, 8))
        controls.pack(fill="x")
        for label, variable, choices in (
            ("Tool", self.tool, TOOLS), ("Material", self.material, tuple(MATERIALS)),
            ("Ramp rises", self.rise, ("pos_x", "neg_x", "pos_z", "neg_z")),
            ("Base Y", self.base, ()), ("Height", self.height, ()),
        ):
            ttk.Label(controls, text=label).pack(side="left", padx=(0, 4))
            widget = (ttk.Combobox(controls, textvariable=variable, values=choices,
                                   state="readonly", width=12) if choices else
                      ttk.Entry(controls, textvariable=variable, width=6))
            widget.pack(side="left", padx=(0, 12))

        panes = ttk.Panedwindow(window, orient="horizontal")
        panes.pack(fill="both", expand=True, padx=10)
        self.canvas = tk.Canvas(panes, background="#132029", highlightthickness=0)
        panes.add(self.canvas, weight=3)
        source = ttk.Frame(panes)
        panes.add(source, weight=2)
        self.text = tk.Text(source, wrap="none", undo=True, width=45, font="TkFixedFont")
        vertical = ttk.Scrollbar(source, command=self.text.yview)
        horizontal = ttk.Scrollbar(source, orient="horizontal", command=self.text.xview)
        self.text.configure(yscrollcommand=vertical.set, xscrollcommand=horizontal.set)
        vertical.pack(side="right", fill="y")
        horizontal.pack(side="bottom", fill="x")
        self.text.pack(fill="both", expand=True)
        ttk.Label(window, textvariable=self.details, wraplength=850, padding=(10, 8, 10, 0)).pack(fill="x")
        ttk.Label(window, textvariable=self.status, wraplength=850, padding=(10, 0, 10, 8)).pack(fill="x")

        self.text.bind("<<Modified>>", self.modified)
        self.canvas.bind("<Configure>", lambda event: self.redraw())
        self.canvas.bind("<ButtonPress-1>", self.begin)
        self.canvas.bind("<B1-Motion>", self.drag)
        self.canvas.bind("<ButtonRelease-1>", self.finish)
        self.open(path or EXAMPLE, template=path is None)

    def source(self):
        return self.text.get("1.0", "end-1c")

    def discard(self):
        return self.source() == self.saved or messagebox.askyesno(
            "Unsaved changes", "Discard the unsaved arena changes?", parent=self.window)

    def close(self):
        if self.job is not None:
            self.status.set("Close the running game preview or wait for validation.")
            return
        if self.discard():
            self.window.destroy()

    def choose(self):
        path = filedialog.askopenfilename(filetypes=[("Arena TOML", "*.toml")])
        if path:
            self.open(Path(path))

    def open(self, path, template=False):
        if not self.discard():
            return
        try:
            with path.open("rb") as stream:
                data = stream.read(256 * 1024 + 1)
            if len(data) > 256 * 1024:
                raise ValueError("An arena can contain at most 256 KiB.")
            self.saved = data.decode("utf-8")
        except (OSError, ValueError) as error:
            self.status.set(str(error))
            return
        self.path = None if template else path
        self.text.delete("1.0", "end")
        self.text.insert("1.0", self.saved)
        self.text.edit_reset()
        self.redraw()

    def save(self, as_new=False):
        path = self.path
        if as_new or path is None:
            selected = filedialog.asksaveasfilename(defaultextension=".toml",
                                                    filetypes=[("Arena TOML", "*.toml")])
            if not selected:
                return
            path = Path(selected)
        draft = self.source()
        temporary = None
        try:
            with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as stream:
                temporary = Path(stream.name)
                stream.write(draft.encode("utf-8"))
            temporary.replace(path)
        except OSError as error:
            self.status.set(str(error))
            return
        finally:
            if temporary is not None:
                temporary.unlink(missing_ok=True)
        self.path, self.saved = path, draft
        self.status.set(f"Saved {path}")

    def modified(self, event):
        if not self.text.edit_modified():
            return
        self.text.edit_modified(False)
        if self.drawing is not None:
            self.window.after_cancel(self.drawing)
        self.drawing = self.window.after(180, self.redraw)

    def redraw(self):
        self.drawing = None
        self.canvas.delete("all")
        self.transform = None
        try:
            arena = tomllib.loads(self.source())
            lower, upper = arena["bounds"]["min"], arena["bounds"]["max"]
            width, depth = upper[0] - lower[0], upper[2] - lower[2]
            if not (all(abs(value) <= 512 for value in (*lower, *upper))
                    and 3 <= width <= 1024 and 3 <= depth <= 1024):
                raise ValueError("Use X and Z spans of at least 3 units within ±512.")
            canvas_width, canvas_height = self.canvas.winfo_width(), self.canvas.winfo_height()
            if min(canvas_width, canvas_height) <= 56:
                return
            scale = min((canvas_width - 56) / width, (canvas_height - 56) / depth)
            origin_x = (canvas_width - width * scale) / 2 - lower[0] * scale
            origin_z = (canvas_height - depth * scale) / 2 - lower[2] * scale

            def point(position):
                return origin_x + position[0] * scale, origin_z + position[2] * scale

            self.canvas.create_rectangle(*point(lower), *point(upper), fill="#263942", outline="#7595a2")
            for kind in ("solids", "ramps"):
                for entry in arena.get(kind, []):
                    bounds = entry["bounds"]
                    first, last = point(bounds["min"]), point(bounds["max"])
                    color = MATERIALS.get(entry["material"], "#b2729a")
                    self.canvas.create_rectangle(*first, *last, fill=color, outline="#15242b",
                                                 stipple="gray50" if kind == "ramps" else "")
            operation = arena.get("operation", {})
            sites = list(operation.get("relays", []))
            if "extraction" in operation:
                sites.append(operation["extraction"])
            for site in sites:
                center_x, center_z = point(site["position"])
                radius = site["radius"] * scale
                self.canvas.create_oval(center_x - radius, center_z - radius,
                                        center_x + radius, center_z + radius, outline="#f5ebbe", width=2)
                self.canvas.create_text(center_x, center_z, text=site["label"], fill="#f5ebbe")
            for spawn in arena.get("spawns", []):
                center_x, center_z = point(spawn["position"])
                color = MATERIALS[spawn["team"].lower()]
                yaw = spawn["yaw"]
                self.canvas.create_oval(center_x - 4, center_z - 4, center_x + 4, center_z + 4,
                                        fill=color, outline="")
                self.canvas.create_line(center_x, center_z, center_x + math.sin(yaw) * 15,
                                        center_z - math.cos(yaw) * 15, fill=color, width=2)
            self.transform = (scale, origin_x, origin_z, lower, upper)
            mark = " *" if self.source() != self.saved else ""
            self.details.set(f"{self.path or 'Untitled arena'}{mark}  |  +X right, +Z down  |  Drag to draw, click to place a start")
        except (ValueError, KeyError, TypeError, IndexError, tk.TclError) as error:
            self.details.set(f"Map drawing paused: {error}")

    def grid_point(self, event):
        scale, origin_x, origin_z, lower, upper = self.transform
        return tuple(min(upper[axis], max(lower[axis], round(value / scale * 4) / 4))
                     for axis, value in ((0, event.x - origin_x), (2, event.y - origin_z)))

    def begin(self, event):
        if self.transform:
            self.start = self.grid_point(event)
            self.anchor = (event.x, event.y)

    def drag(self, event):
        if self.start is not None and self.tool.get() in ("Solid", "Ramp"):
            self.canvas.delete("draft")
            self.canvas.create_rectangle(*self.anchor, event.x, event.y,
                                         outline="#fff0ad", dash=(4, 2), tags="draft")

    def finish(self, event):
        self.canvas.delete("draft")
        start, self.start = self.start, None
        if start is None or self.transform is None:
            return
        end = self.grid_point(event)
        tool = self.tool.get()
        if tool == "Inspect":
            self.status.set(f"X {end[0]:g}  |  Z {end[1]:g}")
            return
        try:
            base, height = float(self.base.get()), float(self.height.get())
            if not math.isfinite(base + height) or height <= 0:
                raise ValueError("Use a finite elevation and a positive height.")
        except ValueError as error:
            self.status.set(str(error))
            return
        if tool.endswith(" start"):
            team = tool.split()[0]
            yaw = 0 if team == "Aqua" else math.pi
            addition = f'[[spawns]]\nposition = [{end[0]}, {base}, {end[1]}]\nyaw = {yaw}\nteam = "{team}"'
        else:
            min_x, max_x = sorted((start[0], end[0]))
            min_z, max_z = sorted((start[1], end[1]))
            if min_x == max_x or min_z == max_z:
                self.status.set("Drag across at least one grid unit on each axis.")
                return
            bounds = f"min = [{min_x}, {base}, {min_z}], max = [{max_x}, {base + height}, {max_z}]"
            addition = f'[[{tool.lower()}s]]\nbounds = {{ {bounds} }}\nmaterial = "{self.material.get()}"'
            if tool == "Ramp":
                addition += f'\nrises = "{self.rise.get()}"'
        self.text.edit_separator()
        self.text.insert("end-1c", f"\n\n{addition}\n")
        self.text.edit_separator()
        self.text.see("end")

    def run(self, action):
        if self.job is not None:
            self.status.set("Close the running game preview or wait for validation.")
            return
        draft = self.source()
        folder = tempfile.TemporaryDirectory(prefix="ruststrike-editor-")
        map_path = Path(folder.name) / "arena.toml"
        output_path = Path(folder.name) / "output.txt"
        try:
            map_path.write_bytes(draft.encode("utf-8"))
            command = [self.client, "--map", map_path]
            if self.catalog:
                command.extend(("--content", self.catalog))
            if action:
                command.append(action)
            with output_path.open("wb") as output:
                self.job = subprocess.Popen(command, cwd=ROOT, stdout=output, stderr=subprocess.STDOUT)
        except OSError as error:
            folder.cleanup()
            self.status.set(str(error))
            return

        def finish_job():
            result = self.job.poll()
            if result is None:
                self.window.after(150, finish_job)
                return
            self.job = None
            report = output_path.read_text(encoding="utf-8", errors="replace").strip()
            folder.cleanup()
            if result != 0:
                messagebox.showerror("RustStrike diagnostics", report or f"Exit status {result}", parent=self.window)
            self.status.set(report.splitlines()[0] if report else "RustStrike exited.")

        self.status.set("RustStrike is running…")
        self.window.after(150, finish_job)


def main():
    parser = argparse.ArgumentParser(description="Edit and preview original RustStrike version 1 arenas")
    parser.add_argument("map", type=Path, nargs="?")
    parser.add_argument("--client", type=Path, required=True)
    parser.add_argument("--content", type=Path)
    args = parser.parse_args()
    if not args.client.is_file():
        parser.error(f"client executable does not exist: {args.client}")
    window = tk.Tk()
    Editor(window, args.client.resolve(), args.map, args.content and args.content.resolve())
    window.mainloop()


if __name__ == "__main__":
    main()
