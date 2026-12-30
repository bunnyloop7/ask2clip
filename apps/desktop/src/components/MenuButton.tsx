import { useEffect, useRef, useState } from 'react';

export interface MenuItem {
  label: string;
  title?: string;
  disabled?: boolean;
  isDanger?: boolean;
  /** Starts a new group. */
  isSeparated?: boolean;
  onSelect: () => void;
}

/** A button that opens a list of actions. It closes on Escape and on a click or focus outside. */
export function MenuButton({ label, items }: { label: string; items: readonly MenuItem[] }) {
  const ref = useRef<HTMLDetailsElement>(null);
  const [isOpen, setIsOpen] = useState(false);

  const close = () => {
    const menu = ref.current;
    if (!menu) return;
    // The focus must not be lost with the list.
    if (menu.contains(document.activeElement)) menu.querySelector('summary')?.focus();
    menu.open = false;
  };

  useEffect(() => {
    if (!isOpen) return;
    const onOutside = (event: Event) => {
      const menu = ref.current;
      if (menu && !menu.contains(event.target as Node)) menu.open = false;
    };
    // On the document, so that it runs before the shortcuts of the window.
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.code !== 'Escape' || event.isComposing) return;
      event.preventDefault();
      close();
    };
    document.addEventListener('pointerdown', onOutside);
    document.addEventListener('focusin', onOutside);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onOutside);
      document.removeEventListener('focusin', onOutside);
      document.removeEventListener('keydown', onKeyDown);
    };
  });

  return (
    <details ref={ref} className="menu" onToggle={(event) => setIsOpen(event.currentTarget.open)}>
      {/* `tabIndex`: WebKit leaves it out of the Tab order unless told otherwise. */}
      <summary tabIndex={0}>{label}</summary>
      <div className="menu-items">
        {items.map((item) => (
          <button
            key={item.label}
            type="button"
            tabIndex={0}
            className={[
              'menu-item btn-ghost btn-sm',
              item.isDanger && 'btn-danger',
              item.isSeparated && 'menu-separated',
            ]
              .filter(Boolean)
              .join(' ')}
            title={item.title}
            disabled={item.disabled}
            onClick={() => {
              close();
              item.onSelect();
            }}
          >
            {item.label}
          </button>
        ))}
      </div>
    </details>
  );
}
