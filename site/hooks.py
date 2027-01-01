"""The pages are written for GitHub. This makes the same files work as a website."""
import re

REPO = "https://github.com/Percona-Lab/FunDB/blob/main/"


def on_page_markdown(text, page, **_):
    depth = page.file.src_uri.count("/")
    out, code = [], False
    for line in text.split("\n"):
        if line.lstrip().startswith("```"):
            code = not code
        if not code:
            # Files outside of docs/ are on GitHub.
            line = re.sub(r"\]\((?:\.\./){%d}([^)]+)\)" % (depth + 1), lambda m: f"]({REPO}{m[1]})", line)
            # GitHub starts a list right after a paragraph, and needs two spaces for the next level.
            item = re.match(r"( *)([-*]|\d+\.) ", line)
            if item:
                line = " " * len(item[1]) + line
                before = out[-1] if out else ""
                if before.strip() and not re.match(r" *([-*]|\d+\.) ", before) and not before.startswith(" "):
                    out.append("")
        out.append(line)
    return "\n".join(out)
