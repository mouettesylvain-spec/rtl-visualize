#!/usr/bin/env python3
"""closure.py TOP ROOT... : print a filelist with only the files TOP needs (packages first)."""
import re, sys, pathlib
top, roots = sys.argv[1], sys.argv[2:]
defs, text = {}, {}
for r in roots:
    for p in sorted(pathlib.Path(r).rglob('*.sv')):
        s = re.sub(r'//[^\n]*|/\*.*?\*/', '', p.read_text(errors='replace'), flags=re.S)
        text[p] = s
        for m in re.finditer(r'^\s*(?:module|package|interface)\s+(?:automatic\s+)?(\w+)', s, re.M):
            defs.setdefault(m.group(1), p)
order, seen = [], set()
def visit(p):
    if p in seen: return
    seen.add(p)
    for w in dict.fromkeys(re.findall(r'\b\w+\b', text[p])):
        if w in defs and defs[w] != p: visit(defs[w])
    order.append(p)
visit(defs[top])
print('\n'.join(str(p.resolve()) for p in order))
