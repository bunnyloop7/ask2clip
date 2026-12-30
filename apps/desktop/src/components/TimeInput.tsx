import { isTimeEdit } from '@ask2clip/core';
import { useRef, useState } from 'react';

type Props = Omit<React.InputHTMLAttributes<HTMLInputElement>, 'value' | 'onChange'> & {
  value: string;
  onText: (text: string) => void;
  /** `+5`, `-0.5` or `=30` on Enter or on leaving the field. */
  onEdit: (text: string) => void;
};

/**
 * A time field. A text that changes the previous time stays here until it is applied, so the range
 * stays as it was while it is typed.
 */
export function TimeInput({ value, onText, onEdit, onFocus, onBlur, onKeyDown, ...props }: Props) {
  const [draft, setDraft] = useState<{ text: string; over: string } | null>(null);
  const valueOnFocus = useRef(value);
  // A value set from outside, for example by a handle, ends the draft.
  const pending = draft !== null && draft.over === value ? draft.text : null;

  const apply = (text: string) => {
    setDraft(null);
    onEdit(text);
  };

  return (
    <input
      {...props}
      value={pending ?? value}
      onChange={(event) => {
        const text = event.target.value;
        if (!isTimeEdit(text) && !(pending !== null && text === '')) {
          setDraft(null);
          onText(text);
          return;
        }
        // The field may have been emptied before the sign was typed.
        const over = pending === null && value === '' ? valueOnFocus.current : value;
        if (over !== value) onText(over);
        setDraft({ text, over });
      }}
      onFocus={(event) => {
        valueOnFocus.current = value;
        onFocus?.(event);
      }}
      onBlur={(event) => {
        if (pending === null) onBlur?.(event);
        else apply(pending);
      }}
      onKeyDown={(event) => {
        if (pending !== null && event.key === 'Enter' && !event.nativeEvent.isComposing) {
          event.preventDefault();
          // Ctrl+Enter would otherwise export the range from before this edit.
          event.stopPropagation();
          apply(pending);
        } else {
          onKeyDown?.(event);
        }
      }}
    />
  );
}
