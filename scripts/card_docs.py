# SPDX-License-Identifier: GPL-2.0-only
"""Regenerate the localized card tables. No network, no version changes."""
import argparse
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DATA = json.loads((ROOT/"docs/cards.json").read_text(encoding="utf8"))
BINDINGS = json.loads((ROOT/"sdk/radio/catalog.json").read_text(encoding="utf8"))["bindings"]
URL = "https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md"
GIT = "https://github.com/AybarsBarut/Archura-Windrop"
LABELS = {
    "en": "Adapter status & evidence|Concurrent / On demand|On demand|Experimental|In progress|Not supported|All supported cards",
    "zh-CN": "网卡等级与实测依据|同时 / 按需|按需|实验性|适配中|暂未适配|已适配",
    "zh-Hant": "網卡等級與實測依據|同時 / 按需|按需|實驗性|適配中|暫不支援|已支援",
    "es": "Compatibilidad y pruebas|Simultáneo / Bajo demanda|Bajo demanda|Experimental|En desarrollo|Sin soporte|Compatibles",
    "fr": "Compatibilité et tests|Simultané / À la demande|À la demande|Expérimental|En cours|Non pris en charge|Compatibles",
    "ja": "対応状況と実測記録|同時 / オンデマンド|オンデマンド|実験的|対応中|未対応|対応済み",
    "ko": "지원 현황 및 테스트|동시 / 온디맨드|온디맨드|실험적|개발 중|미지원|지원됨",
    "ru": "Поддержка и тесты|Одновременно / По запросу|По запросу|Экспериментально|В работе|Не поддерживается|Поддерживается",
    "uk": "Підтримка та тести|Одночасно / На вимогу|На вимогу|Експериментально|У роботі|Без підтримки|Підтримується",
}


def backend(c):
    if c["tier"] in ("progress","none"):
        return "—"
    bus = "USB" if c["mode"] == "usb" else "PCI"
    return BINDINGS[bus+":"+c["ids"][0]]["backend"]


def matrix(lang, wiki=False):
    title, both, demand, exp, progress, no, yes = LABELS[lang].split("|")
    modes = dict(both=both, demand=demand, exp=both+" 🧪", five=both+" (5 GHz)",
                 usb=demand+" · USB", none="—", lan="LAN")
    prefix = "docs/" if lang=="en" else "../"
    out = []
    for c in DATA["cards"]:
        tier=c["tier"]
        label={"progress":progress,"none":no}.get(tier,tier.title())
        if not wiki and tier not in ("progress","none"):
            label=f'<img src="{prefix}badges/tier-{tier}.png" alt="{label}" height="24">'
        mode=modes[c["mode"]]
        if c.get("experimental"):
            mode+=" 🧪"
        name=c["name"]
        ids=" ".join(c["ids"])
        if c.get("board"):
            ids+=" · "+c["board"]
        refs=" ".join(f"[#{n}]({GIT}/issues/{n})" for n in c["refs"])
        if wiki:
            note=c.get("localized",{}).get(lang,c["zh" if lang=="zh-CN" else "en"])
            if "speed" in c:
                note+=" TX / RX: "+" / ".join(str(x or "—") for x in c["speed"])+" MB/s."
            out.append(f'| {c["vendor"]} {name} | {ids} | {mode} | {label} | {note} {refs} |')
        elif tier not in ("progress","none"):
            extra = c.get("localized",{}).get(lang,c["zh"] if lang=="zh-CN" else c["en"] if lang=="en" else "")
            if "speed" in c:
                extra+=" TX / RX: "+" / ".join(str(x or "—") for x in c["speed"])+" MB/s"
            notes = " ".join((extra,refs)).strip()
            if notes:
                label+="<br><sub>"+notes+"</sub>"
            out.append(f'| **{c["vendor"]}** | '+chr(96)+backend(c)+chr(96)+f' | {name}<br><sub>{ids}</sub> | {mode} | {label} |')
    if not wiki:
        out.extend(["",f"**[{title} ↗]({URL}?lang={lang})** · {yes} / {progress} / {no} · {DATA['asOf']}"])
        if lang in ("en","zh-CN"):
            summary = ("TX / RX 为竞速榜 AirDrop 同时模式各方向最高累计均速，非峰值；— 表示暂无记录。合并型号不拆分。"
                if lang=="zh-CN" else "TX / RX are top per-direction concurrent AirDrop race averages, not peaks. A dash means no result. Grouped models are not split.")
            out.extend(["",summary+f" [Race](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md) · [Card Lab]({prefix}CARD-LAB.md)"])
    return "\n".join(out)


def replace(s, start, end, data):
    left, right="<!-- cards:begin -->", "<!-- cards:end -->"
    if left in s:
        start, end = s.index(left), s.index(right)+len(right)
    return s[:start]+left+"\n"+data+"\n"+right+s[end:]


def render(path):
    s=path.read_text(encoding="utf8")
    if path.parent.name=="wiki":
        zh=path.name=="Supported-Cards.md"
        lang="zh-CN" if zh else "en"
        head=("型号 | 硬件 ID | 模式 | 等级 / 进度 | 实测与待测" if zh else "Adapter | Hardware ID | Mode | Tier / status | Evidence & pending tests")
        intro=("已适配指主线内置。钻石：并发稳定且双向实测均达 20 MB/s；铂金：稳定并发和归还；黄金：稳定按需和归还；白银：已跑通双向但样本或能力有限；青铜：已内置待双向验证。适配中不代表当前版本可用。"
               if zh else "Built-in: Diamond = stable concurrent with 20+ MB/s both ways; Platinum = stable concurrent and restore; Gold = stable on demand and restore; Silver = two-way but limited; Bronze = awaiting two-way tests. Work in progress is not shipped.")
        note=("TX / RX：竞速榜同时模式 AirDrop 累计均速各方向最高值，非峰值。仅列出部分未适配型号。RTL8821CU 仅用 MI_02，需禁用内置 MI_00 蓝牙并搭配支持 BLE 外设角色的外置蓝牙。"
              if zh else "TX / RX: best concurrent AirDrop race averages, not peaks. Unsupported examples are not exhaustive. RTL8821CU: use MI_02 only, disable internal MI_00 Bluetooth and use external BLE with the peripheral role.")
        block=f"[{LABELS[lang].split('|')[0]}]({URL}?lang={lang}) · {DATA['asOf']} · [Race](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md)\n\n{intro}\n\n{note}\n\n| {head} |\n|---|---|---|---|---|\n"+matrix(lang,True)
        if "<!-- cards:begin -->" in s:
            return replace(s,0,0,block)
        return replace(s,s.index("### Intel"),s.index("## 表格里的几个关键词" if zh else "## What the table terms mean")-2,block)
    lang="en" if path.name=="README.md" else path.name.split(".")[1]
    if "<!-- cards:begin -->" in s:
        header=s.split("<!-- cards:begin -->\n")[1].splitlines()[:2]
        return replace(s,0,0,"\n".join(header)+"\n"+matrix(lang))
    first=re.search(r"(?m)^\| \*\*Intel\*\*.*?tier-diamond.*$",s).start()
    start=s.rfind("\n",0,s.rfind("\n",0,first-1))+1
    end=max(m.end() for m in re.finditer(r"(?m)^\|.*tier-unsupported.*$",s))
    return replace(s,start,end,s[start:first]+matrix(lang))


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument("--write",action="store_true")
    args=parser.parse_args()
    represented=set()
    for c in DATA["cards"]:
        if c["tier"] in ("progress","none"):
            continue
        for hwid in c["ids"]:
            key=("USB:" if c["mode"]=="usb" else "PCI:")+hwid
            if BINDINGS[key]["backend"]!=backend(c):
                raise ValueError(key)
            represented.add(key)
    if represented!=set(BINDINGS):
        raise ValueError("Missing bindings: "+str(set(BINDINGS)-represented))
    for path in [ROOT/"README.md",*sorted((ROOT/"docs/readme").glob("README.*.md")),
                 *sorted((ROOT/"docs/wiki").glob("Supported-Cards*.md"))]:
        output=render(path)
        if output != path.read_text(encoding="utf8"):
            if not args.write:
                raise ValueError(f"Outdated {path}: run python scripts/card_docs.py --write")
            path.write_text(output,encoding="utf8")
    print(len(represented),"binding IDs; localized tables checked")


if __name__=="__main__":
    main()
