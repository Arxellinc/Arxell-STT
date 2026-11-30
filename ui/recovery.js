// Serialize draft checkpoints and atomic archive/new-draft transitions. A failed
// write stays at the head of the queue: later checkpoints cannot overwrite the
// previous recoverable transcript. No recognition or recording is restarted.
export class TranscriptRecovery {
  constructor({ saveDraft, replaceDraft, error, saved = () => {}, delay = 250 }) {
    Object.assign(this, { saveDraft, replaceDraft, error, saved, delay });
    this.queue = [];
    this.pending = null;
    this.timer = null;
    this.running = null;
    this.failed = false;
  }
  begin(previous, next, limit) {
    clearTimeout(this.timer);
    this.timer = null;
    this.pending = null;
    this.queue.push({ previous: structuredClone(previous), next: structuredClone(next), limit });
    this.drain();
  }
  checkpoint(entry) {
    this.pending = structuredClone(entry);
    // Throttle, don't debounce: continuous speech must not postpone a write.
    if (this.timer === null) this.timer = setTimeout(() => this.flush(), this.delay);
  }
  flush() {
    clearTimeout(this.timer);
    this.timer = null;
    if (this.pending) {
      const job = { entry: this.pending };
      this.pending = null;
      const last = this.queue.at(-1);
      // Never replace the job currently being written or cross a transition.
      if (last?.entry && !(this.running && this.queue.length === 1)) this.queue[this.queue.length - 1] = job;
      else this.queue.push(job);
    }
    return this.drain();
  }
  drain() {
    if (this.running) return this.running;
    if (this.failed || !this.queue.length) return Promise.resolve(!this.failed);
    this.running = Promise.resolve().then(async () => {
      while (this.queue.length) {
        const job = this.queue[0];
        if (job.entry) await this.saveDraft(job.entry);
        else await this.replaceDraft(job.previous, job.next, job.limit);
        this.queue.shift();
      }
      this.saved();
      return true;
    }).catch(error => {
      this.failed = true;
      this.error(error);
      return false;
    }).finally(() => {
      this.running = null;
      if (!this.failed && this.queue.length) this.drain();
    });
    return this.running;
  }
  retry() {
    this.failed = false;
    return this.flush();
  }
}
