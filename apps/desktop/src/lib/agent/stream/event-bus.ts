export type EventHandler<T = unknown> = (event: T) => void;
type Unsubscribe = () => void;

interface ListenerEntry {
  handler: EventHandler;
  once: boolean;
}

export class EventBus {
  private listeners = new Map<string, Set<ListenerEntry>>();

  on<T>(type: string, handler: EventHandler<T>): Unsubscribe {
    return this.addListener(type, handler, false);
  }

  once<T>(type: string, handler: EventHandler<T>): Unsubscribe {
    return this.addListener(type, handler, true);
  }

  private addListener<T>(type: string, handler: EventHandler<T>, once: boolean): Unsubscribe {
    if (!this.listeners.has(type)) {
      this.listeners.set(type, new Set());
    }
    const entry: ListenerEntry = { handler: handler as EventHandler, once };
    this.listeners.get(type)!.add(entry);
    return () => {
      this.listeners.get(type)?.delete(entry);
    };
  }

  emit(type: string, payload: unknown): void {
    const entries = this.listeners.get(type);
    if (!entries) return;
    for (const entry of entries) {
      entry.handler(payload);
    }
    if (entries.size > 0) {
      for (const entry of entries) {
        if (entry.once) {
          entries.delete(entry);
        }
      }
    }
  }

  clear(): void {
    this.listeners.clear();
  }

  listenerCount(type?: string): number {
    if (type) {
      return this.listeners.get(type)?.size ?? 0;
    }
    let count = 0;
    for (const set of this.listeners.values()) {
      count += set.size;
    }
    return count;
  }
}

export const globalEventBus = new EventBus();
