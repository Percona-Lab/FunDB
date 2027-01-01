"""Draws the diagrams in docs/assets: python3 site/diagrams.py"""
import html, pathlib

OUT = pathlib.Path(__file__).parent.parent / "docs/assets"
C = {  # fill, border
    "app": ("#eef1f5", "#7a8699"), "proxy": ("#fff4dc", "#b98a1d"), "fundb": ("#e3e8fb", "#3f51b5"),
    "fdb": ("#e0f2ee", "#1f7a68"), "ext": ("#f6e9f3", "#98487f"), "plain": ("#ffffff", "#9aa3b2"),
}


class Drawing:
    def __init__(self, w, h, title):
        self.w, self.h, self.title, self.s = w, h, title, []

    def text(self, x, y, t, size=13, weight=400, anchor="middle", fill="#1d2330"):
        self.s.append(f'<text x="{x}" y="{y}" font-size="{size}" font-weight="{weight}" text-anchor="{anchor}" fill="{fill}">{html.escape(t)}</text>')

    def group(self, x, y, w, h, label, below=False):
        self.s.append(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="10" fill="#f8f9fb" stroke="#b6bdc9" stroke-dasharray="5 4"/>')
        self.text(x + 12, y + h - 9 if below else y + 19, label, 12, 600, "start", "#4a5365")

    def box(self, x, y, w, h, kind, title, *lines):
        f, b = C[kind]
        self.s.append(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="6" fill="{f}" stroke="{b}" stroke-width="1.4"/>')
        top = y + h / 2 - 8 * len(lines) + 4.5
        self.text(x + w / 2, top, title, 13, 600)
        for i, l in enumerate(lines):
            self.text(x + w / 2, top + 16 * (i + 1), l, 11.5, 400, "middle", "#3b4353")

    def arrow(self, pts, label="", at=None, both=False, dash=False, anchor="start"):
        d = "M" + " L".join(f"{x} {y}" for x, y in pts)
        self.s.append(f'<path d="{d}" fill="none" stroke="#4a5365" stroke-width="1.5" marker-end="url(#a)"'
                      + (' marker-start="url(#a)"' if both else "") + (' stroke-dasharray="5 4"' if dash else "") + "/>")
        if label:
            self.text(at[0], at[1], label, 11.5, 400, anchor, "#3b4353")

    def save(self, name):
        (OUT / name).write_text(
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {self.w} {self.h}" width="{self.w}" height="{self.h}" role="img" '
            f'font-family="system-ui, -apple-system, Segoe UI, Roboto, sans-serif"><title>{html.escape(self.title)}</title>'
            '<defs><marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">'
            '<path d="M0 0 L10 5 L0 10 z" fill="#4a5365"/></marker></defs>'
            f'<rect width="{self.w}" height="{self.h}" rx="12" fill="#ffffff"/>' + "\n".join(self.s) + "</svg>\n")


def design():
    d = Drawing(800, 520, "An application talks to FunDB, which turns SQL into transactions of FoundationDB")
    d.box(250, 20, 300, 44, "app", "Application", "any MySQL or MariaDB driver")
    d.arrow([(400, 64), (400, 112)], "MySQL protocol", (410, 92))
    d.group(40, 114, 720, 176, "FunDB server: keeps no data of its own")
    d.box(60, 146, 205, 56, "fundb", "Connections", "logins, TLS, protocol")
    d.box(297, 146, 205, 56, "fundb", "SQL", "parser, optimizer, execution")
    d.box(535, 146, 205, 56, "fundb", "Tables", "rows, indexes, definitions")
    d.box(60, 220, 442, 52, "fundb", "Row locks", "shared with the other FunDB servers")
    d.box(535, 220, 205, 52, "fundb", "Client of FoundationDB", "many requests at the same time")
    d.arrow([(265, 174), (295, 174)]); d.arrow([(502, 174), (533, 174)]); d.arrow([(637, 202), (637, 218)])
    d.group(40, 342, 720, 158, "FoundationDB cluster, unmodified")
    d.box(60, 376, 205, 104, "fdb", "Proxies, resolvers", "give out versions,", "check for conflicts", "at commit")
    d.box(297, 376, 205, 104, "fdb", "Transaction logs", "a commit is done", "when it is on the disks", "of several machines")
    d.box(535, 376, 205, 104, "fdb", "Storage servers", "ordered keys in shards,", "each on 2 or 3 machines")
    d.arrow([(560, 272), (560, 316), (245, 316), (245, 374)], "versions, commits", (255, 311))
    d.arrow([(690, 272), (690, 374)], "reads", (698, 320))
    d.arrow([(265, 428), (295, 428)]); d.arrow([(502, 428), (533, 428)])
    d.save("design.svg")


def single():
    d = Drawing(800, 190, "One machine with FunDB and FoundationDB")
    d.box(20, 74, 130, 56, "app", "Application")
    d.group(230, 20, 550, 150, "One machine, from 1 GB of memory")
    d.arrow([(150, 102), (268, 102)], "port 3306", (162, 94))
    d.box(270, 62, 140, 80, "fundb", "fundb", "SQL")
    d.arrow([(410, 102), (478, 102)], "4500", (430, 94))
    d.box(480, 62, 140, 80, "fdb", "fdbserver", "one process", "does everything")
    d.arrow([(620, 102), (658, 102)])
    d.box(660, 62, 100, 80, "plain", "Disk", "one copy")
    d.save("deploy-single.svg")


def three():
    d = Drawing(800, 530, "Three machines that each run FunDB and FoundationDB, behind a proxy")
    d.box(250, 18, 300, 40, "app", "Applications")
    d.arrow([(400, 58), (400, 88)])
    d.box(250, 90, 300, 48, "proxy", "TCP proxy, such as HAProxy", "or a list of addresses in the driver")
    for i in range(3):
        x = 20 + i * 260
        d.group(x, 190, 240, 322, f"Machine {i + 1}")
        d.arrow([(400 + (i - 1) * 100, 138), (400 + (i - 1) * 100, 164), (x + 120, 164), (x + 120, 222)] if i != 1 else [(400, 138), (400, 222)])
        d.box(x + 20, 224, 200, 50, "fundb", "fundb", "port 3306")
        d.arrow([(x + 120, 274), (x + 120, 312)])
        d.box(x + 20, 314, 200, 46, "fdb", "stateless, 2 processes", "versions, conflicts")
        d.box(x + 20, 368, 200, 40, "fdb", "log, 1 process")
        d.box(x + 20, 416, 200, 46, "fdb", "storage, 4 processes", "part of the data")
        d.box(x + 20, 470, 200, 30, "plain", "backup_agent")
    d.arrow([(220 + 22, 249), (298, 249)], both=True, dash=True)
    d.arrow([(502, 249), (558, 249)], both=True, dash=True)
    d.arrow([(242, 388), (298, 388)], both=True)
    d.arrow([(502, 388), (558, 388)], both=True)
    d.text(410, 184, "MySQL protocol", 11.5, 400, "start", "#3b4353")
    d.save("deploy-three.svg")


def large():
    d = Drawing(800, 560, "FunDB servers and FoundationDB on machines of their own")
    for i in range(4):
        d.box(60 + i * 175, 18, 155, 40, "app", "Application")
        d.arrow([(137 + i * 175, 58), (137 + i * 175, 88)])
    d.box(60, 90, 680, 40, "proxy", "TCP proxies, two or more")
    d.group(40, 184, 720, 112, "SQL: add a server when CPU is short. It is ready in seconds", True)
    for i in range(4):
        d.arrow([(137 + i * 175, 130), (137 + i * 175, 200)])
        d.box(60 + i * 175, 202, 155, 64, "fundb", f"fundb {i + 1}", "16 cores, 32 GB")
    for i in range(3):
        d.arrow([(217 + i * 175, 234), (233 + i * 175, 234)], both=True, dash=True)
    d.arrow([(400, 296), (400, 344)], "every server talks to every process of the cluster", (410, 324))
    d.group(40, 346, 720, 196, "Data: add machines when disk or CPU is short. Data moves by itself")
    for i in range(6):
        x = 56 + i * 116
        d.box(x, 380, 108, 30, "plain", f"Machine {i + 1}")
        d.box(x, 416, 108, 36, "fdb", "stateless")
        d.box(x, 456, 108, 30, "fdb", "log")
        d.box(x, 490, 108, 40, "fdb", "storage", "2 or more")
    d.save("deploy-large.svg")


def around():
    d = Drawing(800, 430, "What is connected to a FunDB cluster")
    d.group(260, 20, 280, 390, "FunDB cluster")
    d.box(280, 52, 240, 150, "fundb", "FunDB servers", "shop: port 3306", "tenant a: port 3307", "tenant b: port 3308", "branch dev1: port 3401")
    d.arrow([(400, 202), (400, 248)], both=True)
    d.box(280, 250, 240, 140, "fdb", "FoundationDB", "one range of keys", "for each instance;", "a branch stores only", "what is different")
    d.box(20, 40, 170, 56, "ext", "MySQL or MariaDB", "the old database")
    d.arrow([(190, 68), (278, 68)], "binary log", (197, 61))
    d.box(20, 130, 170, 56, "ext", "MySQL", "a way back, reports")
    d.arrow([(280, 158), (192, 158)], "binary log", (197, 151))
    d.box(20, 250, 170, 56, "ext", "AI agents", "MCP server, skills")
    d.arrow([(190, 278), (230, 278), (230, 190), (278, 190)], "SQL", (197, 272))
    d.box(610, 40, 170, 56, "ext", "Prometheus, Grafana", "metrics, alarms")
    d.arrow([(522, 68), (608, 68)], "metrics", (543, 61))
    d.box(610, 130, 170, 56, "ext", "Files or S3", "CSV, Parquet, DuckDB")
    d.arrow([(522, 158), (608, 158)], "exports", (543, 151))
    d.box(610, 292, 170, 56, "ext", "Files or S3", "backup to any moment")
    d.arrow([(522, 320), (608, 320)], "backup", (543, 313))
    d.save("deploy-around.svg")


for f in (design, single, three, large, around):
    f()
