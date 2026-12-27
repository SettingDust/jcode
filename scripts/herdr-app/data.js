import { agents, focused, home, readTextFile } from 'herdr';

// Never infer a session from a title or cwd. Two tabs can share both.
export function current() {
  const focus = focused();
  const id = focus?.shown ?? focus?.terminal;
  return agents().find(a => a.address === id && a.app === 'jcode' && /^[\w-]+$/.test(id));
}

export async function snapshot(id) {
  try {
    const raw = await readTextFile(`${home()}/.jcode/herdr-panels/${id}.json`);
    return raw ? JSON.parse(raw) : null;
  } catch { return null; }
}

// Older Windows clients sometimes leave their process label as the title.
import { icons } from './icons.js';
export function readable(title) {
  const text = title.trim().replace(/ \[self-dev\]$/, '');
  const match = text.match(/^(?:\p{Emoji_Presentation}\s+)?(?:jcode:[cd]:(?:[^/]+\/)?|jcode(?:\/\S+)?\s+)([\w-]+)$/iu);
  if (!match) return text;
  const name = match[1];
  return `${icons[name.toLowerCase()] ?? '💫'} ${name[0].toUpperCase()}${name.slice(1)}`;
}
