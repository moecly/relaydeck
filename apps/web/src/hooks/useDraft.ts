import { useCallback, useEffect, useRef, useState } from "react";
import type { SetStateAction } from "react";

export function useDraft<T>(serverValue: T, serverKey: string) {
  const [value, setValueState] = useState<T>(serverValue);
  const [dirty, setDirty] = useState(false);
  const valueRef = useRef(value);
  const serverRef = useRef(serverValue);
  const serverKeyRef = useRef(serverKey);
  const lastKeyRef = useRef(serverKey);
  const dirtyRef = useRef(dirty);

  valueRef.current = value;
  serverRef.current = serverValue;
  serverKeyRef.current = serverKey;
  dirtyRef.current = dirty;

  useEffect(() => {
    if (serverKey === lastKeyRef.current) return;
    lastKeyRef.current = serverKey;
    if (!dirtyRef.current) setValueState(serverValue);
  }, [serverKey, serverValue]);

  const update = useCallback((next: SetStateAction<T>) => {
    setValueState((current) =>
      typeof next === "function" ? (next as (previous: T) => T)(current) : next,
    );
    setDirty(true);
  }, []);

  const reset = useCallback(() => {
    lastKeyRef.current = serverKeyRef.current;
    setValueState(serverRef.current);
    setDirty(false);
  }, []);

  const markSaved = useCallback((saved: T) => {
    lastKeyRef.current = JSON.stringify(saved);
    if (Object.is(valueRef.current, saved)) {
      setValueState(saved);
      setDirty(false);
    }
  }, []);

  return { value, dirty, update, reset, markSaved };
}
