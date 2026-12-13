import type { JSX } from 'solid-js';
import { displayShortcut } from '../keymap';
import './Kbd.css';

export default function Kbd(props: { children: JSX.Element }) {
  const label = () => {
    const value = props.children;
    return typeof value === 'string' ? displayShortcut(value) : value;
  };
  return <kbd class="nl-kbd">{label()}</kbd>;
}
