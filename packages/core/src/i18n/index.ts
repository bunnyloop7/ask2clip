import type { Locale } from '../generated/contracts';
import { en, type MessageCatalog, type MessageKey } from './en';
import { ja } from './ja';
import { ko } from './ko';
import { zh } from './zh';

export type { MessageCatalog, MessageKey };

export const MESSAGES: Record<Locale, MessageCatalog> = {
  en,
  zh,
  ja,
  ko,
};

export function messagesFor(locale: Locale): MessageCatalog {
  return MESSAGES[locale] ?? MESSAGES.en;
}
