import { readonly, ref } from 'vue';
import zhCN from './zh-CN';

export const languages = { en: 'English', 'zh-CN': '简体中文' } as const;
export type Locale = keyof typeof languages;
const storageKey = 'margatroid.locale';
const preference = ref<Locale>('en');
export const locale = readonly(preference);

// The English source string is also the fallback. Never interpret translations as HTML.
const catalogs: Record<Locale, Record<string, string>> = { en: {}, 'zh-CN': zhCN };

function isLocale(value: unknown): value is Locale {
  return typeof value === 'string' && Object.hasOwn(languages, value);
}

export function t(source: string, args?: Record<string, unknown>): string {
  const catalog = catalogs[preference.value];
  const text = Object.hasOwn(catalog, source) ? catalog[source]! : source;
  return interpolate(text, args);
}

export function interpolate(text: string, args?: Record<string, unknown>): string {
  if (!args) return text;
  return text.replace(/\{(\w+)\}/g, (match, key: string) =>
    Object.hasOwn(args, key) ? String(args[key]) : match,
  );
}

function applyLocale(value: unknown) {
  preference.value = isLocale(value) ? value : 'en';
  if (typeof document !== 'undefined') {
    document.documentElement.lang = preference.value;
    document.title = t(originalTitle);
  }
}

export function setLocale(value: string) {
  if (!isLocale(value)) return;
  applyLocale(value);
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(storageKey, value);
  } catch {
    // Storage may be disabled. The current page still works for this session.
  }
}

// The shell and both bundled srcdoc Drivers share the same origin. Storage
// events update other documents without reloading a frame or losing its draft.
const originalTitle = typeof document === 'undefined' ? '' : document.title;
if (typeof window !== 'undefined') {
  try {
    applyLocale(window.localStorage.getItem(storageKey));
    window.addEventListener('storage', (event) => {
      if (
        event.storageArea === window.localStorage &&
        (event.key === storageKey || event.key === null)
      )
        applyLocale(event.newValue);
    });
  } catch {
    applyLocale('en');
  }
}
