// SPDX-License-Identifier: GPL-2.0-only
// The active locale and the L.T / L.F helpers of L10n.cs: strings come from
// app/locales/<code>.json via nd://locale, placeholders keep .NET
// composite-format syntax ("{0}", "{0:P0}", "{0:0.#}", "{{" / "}}").

import type { LocalePayloadDto } from '../types/ipc';

let code = 'en';
let strings: Record<string, string> = {};
const changeHandlers = new Set<(code: string) => void>();

export function setLocale(payload: LocalePayloadDto): void {
  code = payload.code || 'en';
  strings = payload.strings ?? {};
  if (typeof document !== 'undefined') {
    document.documentElement.lang = code;
    document.documentElement.dir = /^(ar|fa|he|ur)\b/i.test(code) ? 'rtl' : 'ltr';
  }
  for (const h of [...changeHandlers]) h(code);
}

export function localeCode(): string {
  return code;
}

/** Runs `handler` after every locale change; returns an unsubscribe function. */
export function onLocaleChange(handler: (code: string) => void): () => void {
  changeHandlers.add(handler);
  return () => changeHandlers.delete(handler);
}

export function hasKey(key: string): boolean {
  return Object.prototype.hasOwnProperty.call(strings, key);
}

/** The localized string for `key`, or the key itself when it is missing. */
export function t(key: string): string {
  const s = strings[key];
  return typeof s === 'string' && s.length > 0 ? s : key;
}

/** `t(key)` with .NET composite-format placeholders filled from `args`. */
export function f(key: string, ...args: unknown[]): string {
  return formatComposite(t(key), args);
}

// ------------------------------------------------------------------ composite format

const numberLocale = (): string => {
  // Intl wants BCP-47; Crowdin codes like "zh-Hans" / "pt-BR" already are.
  try {
    return Intl.getCanonicalLocales(code)[0] ?? 'en';
  } catch {
    return 'en';
  }
};

/**
 * Formats a .NET composite format string: `{index[,alignment][:format]}`,
 * with `{{` and `}}` as literal braces. Unknown indexes render as empty.
 */
export function formatComposite(template: string, args: readonly unknown[]): string {
  let out = '';
  let i = 0;
  while (i < template.length) {
    const ch = template[i]!;
    if (ch === '{') {
      if (template[i + 1] === '{') {
        out += '{';
        i += 2;
        continue;
      }
      const end = template.indexOf('}', i + 1);
      if (end < 0) {
        out += template.slice(i);
        break;
      }
      const spec = template.slice(i + 1, end);
      const m = /^\s*(\d+)\s*(?:,\s*(-?\d+))?\s*(?::(.*))?$/s.exec(spec);
      if (!m) {
        out += template.slice(i, end + 1);
      } else {
        const value = args[Number(m[1])];
        let text = formatValue(value, m[3] ?? '');
        const align = m[2] ? Number(m[2]) : 0;
        if (align > 0) text = text.padStart(align);
        else if (align < 0) text = text.padEnd(-align);
        out += text;
      }
      i = end + 1;
    } else if (ch === '}') {
      out += '}';
      i += template[i + 1] === '}' ? 2 : 1;
    } else {
      out += ch;
      i++;
    }
  }
  return out;
}

function formatValue(value: unknown, format: string): string {
  if (value === null || value === undefined) return '';
  if (!format) return typeof value === 'number' ? formatPlain(value) : String(value);
  const n = typeof value === 'number' ? value : typeof value === 'string' ? Number(value) : NaN;
  if (!Number.isFinite(n)) return String(value);

  const std = /^([PpNnFfDdCcEeXxGg])(\d{0,2})$/.exec(format);
  if (std) return formatStandard(n, std[1]!, std[2] ? Number(std[2]) : undefined);
  return formatCustom(n, format);
}

function formatPlain(n: number): string {
  return Number.isInteger(n) ? String(n) : String(Number(n.toPrecision(15)));
}

function formatStandard(n: number, spec: string, precision: number | undefined): string {
  const loc = numberLocale();
  switch (spec.toUpperCase()) {
    case 'P': {
      const digits = precision ?? 2;
      return new Intl.NumberFormat(loc, {
        style: 'percent',
        minimumFractionDigits: digits,
        maximumFractionDigits: digits,
      }).format(n);
    }
    case 'N': {
      const digits = precision ?? 2;
      return new Intl.NumberFormat(loc, {
        minimumFractionDigits: digits,
        maximumFractionDigits: digits,
        useGrouping: true,
      }).format(n);
    }
    case 'F':
      return n.toFixed(precision ?? 2);
    case 'D': {
      const s = Math.trunc(Math.abs(n)).toString().padStart(precision ?? 0, '0');
      return n < 0 ? `-${s}` : s;
    }
    case 'X': {
      const s = (Math.trunc(n) >>> 0).toString(16).padStart(precision ?? 0, '0');
      return spec === 'X' ? s.toUpperCase() : s;
    }
    case 'E':
      return n.toExponential(precision ?? 6).replace('e', spec === 'E' ? 'E' : 'e');
    case 'C':
      return new Intl.NumberFormat(loc, {
        minimumFractionDigits: precision ?? 2,
        maximumFractionDigits: precision ?? 2,
      }).format(n);
    default:
      return formatPlain(n);
  }
}

/** Custom numeric formats such as "0", "0.0", "0.#", "#,0", "0%", "00". */
function formatCustom(n: number, format: string): string {
  // Only the first section of ";"-separated formats is honoured.
  const section = format.split(';')[0]!;
  let value = n;
  if (section.includes('%')) value *= 100;
  else if (section.includes('‰')) value *= 1000;

  const body = section.replace(/[^0#.,]/g, '');
  const [intPart = '', fracPart = ''] = body.split('.');
  const minFrac = (fracPart.match(/0/g) ?? []).length;
  const maxFrac = minFrac + (fracPart.match(/#/g) ?? []).length;
  const minInt = (intPart.replace(/,/g, '').match(/0/g) ?? []).length;
  const grouping = /[0#],[0#]/.test(intPart);

  let num = new Intl.NumberFormat('en-US', {
    minimumFractionDigits: minFrac,
    maximumFractionDigits: maxFrac,
    minimumIntegerDigits: Math.max(1, minInt),
    useGrouping: grouping,
  }).format(value);
  if (minInt === 0 && /^-?0\./.test(num)) num = num.replace(/^(-?)0\./, '$1.');

  // Re-express in the active locale's separators.
  const parts = new Intl.NumberFormat(numberLocale()).formatToParts(1234.5);
  const decimal = parts.find((p) => p.type === 'decimal')?.value ?? '.';
  const group = parts.find((p) => p.type === 'group')?.value ?? ',';
  num = num.replace(/[.,]/g, (c) => (c === '.' ? decimal : group));

  // Put the number back among the format's literal characters.
  let placed = false;
  let out = '';
  for (let i = 0; i < section.length; i++) {
    const c = section[i]!;
    if ('0#.,'.includes(c)) {
      if (!placed) {
        out += num;
        placed = true;
      }
    } else if (c === '\\' && i + 1 < section.length) {
      out += section[++i];
    } else if (c === '"' || c === "'") {
      const close = section.indexOf(c, i + 1);
      out += section.slice(i + 1, close < 0 ? undefined : close);
      i = close < 0 ? section.length : close;
    } else {
      out += c;
    }
  }
  return placed ? out : num + out;
}

// ------------------------------------------------------------------ helpers

/** Bytes as shown across the app: "512 B", "12 KB", "3.4 MB", "1.2 GB". */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '';
  const KB = 1024;
  const MB = KB * 1024;
  const GB = MB * 1024;
  if (bytes >= GB) return `${formatCustom(bytes / GB, '0.0')} GB`;
  if (bytes >= MB) return `${formatCustom(bytes / MB, '0.0')} MB`;
  if (bytes >= KB) return `${formatCustom(bytes / KB, '0')} KB`;
  return `${Math.round(bytes)} B`;
}

/** The last segment of a Windows or POSIX path; URLs and bare names pass through. */
export function fileNameFromPath(path: string): string {
  if (!path) return '';
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(path)) return path;
  const trimmed = path.replace(/[\\/]+$/, '');
  if (/^[a-z]:$/i.test(trimmed)) return `${trimmed}\\`;
  const idx = Math.max(trimmed.lastIndexOf('\\'), trimmed.lastIndexOf('/'));
  return idx >= 0 ? trimmed.slice(idx + 1) : trimmed;
}
