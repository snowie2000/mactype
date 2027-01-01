import { createContext, useCallback, useContext, useRef, useState, type SetStateAction } from "react";
import type { ExecutionStatus } from "./model";
import { runtime } from "./runtimeAdapter";

export function useExecutionOwner() {
  const [status, publish] = useState<ExecutionStatus | null>(null);
  const pending = useRef<Promise<ExecutionStatus> | null>(null);
  const setStatus = useCallback((next: SetStateAction<ExecutionStatus | null>) => {
    pending.current = null;
    publish(next);
  }, []);
  const load = useCallback((fresh = false) => {
    if (!fresh && pending.current) return pending.current;
    const request = runtime().loadExecutionStatus().then((next) => {
      if (pending.current === request) publish(next);
      return next;
    }).finally(() => {
      if (pending.current === request) pending.current = null;
    });
    pending.current = request;
    return request;
  }, []);
  return { status, setStatus, load };
}

export const ExecutionContext = createContext<ReturnType<typeof useExecutionOwner> | null>(null);

export function useExecutionStatus() {
  const owner = useContext(ExecutionContext);
  if (!owner) throw new Error("Missing execution context");
  return owner;
}
