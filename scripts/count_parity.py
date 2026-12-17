"""Считает статусы паритета по таблице §7 в DECISION.md и сверяет итог.
Запуск: python scripts/count_parity.py [DECISION.md]"""
import re
import sys

path = sys.argv[1] if len(sys.argv) > 1 else "DECISION.md"
text = open(path, encoding="utf-8").read()
# строки вида: | 12 | Узел | ✅ | подтверждение |
rows = re.findall(r"^\|\s*(\d+)\s*\|\s*([^|]+?)\s*\|\s*(✅|🟡|⬜)\s*\|\s*([^|]*?)\s*\|\s*$", text, re.M)
done = sum(1 for r in rows if r[2] == "✅")
part = sum(1 for r in rows if r[2] == "🟡")
todo = sum(1 for r in rows if r[2] == "⬜")
total = len(rows)
nums = [int(r[0]) for r in rows]
assert nums == list(range(1, total + 1)), f"нумерация узлов не 1..{total}: {nums}"
assert done + part + todo == total
assert total == 30, f"ожидалось 30 узлов, найдено {total}"
touched = round(100 * (done + part) / total)
strict = round(100 * done / total)
print(f"✅ {done}  🟡 {part}  ⬜ {todo}  всего {total}")
print(f"затронуто (✅+🟡)/N = {done + part}/{total} = {touched}%")
print(f"сделано строго ✅/N = {done}/{total} = {strict}%")
for r in rows:
    if r[2] == "⬜" and r[3].strip() not in ("нет", "нет, только солнце", "нет, только PNG/PPM 8 бит", "нет, только CLI", "сознательно нет: формат закрыт (Axiom), юр. риск"):
        print("  ⚠ ⬜ без причины:", r[0], r[1], "->", r[3])
