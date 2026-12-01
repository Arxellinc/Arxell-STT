// Download status is a host-owned snapshot as well as an event stream. This
// panel works after a missed startup event or WebView reload; it never selects
// a model or starts inference on behalf of a download-complete event.
export class ModelSetup {
  constructor({ invoke, before = async () => {}, changed = () => {}, error = () => {} }) {
    Object.assign(this, { invoke, before, changed, error });
    this.status = { revision: -1, state: "idle", uses_default: false };
    this.modelState = "missing";
    this.requestError = "";
    this.requesting = false;
    this.label = document.querySelector("#setup-model");
    this.footerStatus = document.querySelector("#footer-model-status");
    this.cancelButton = document.querySelector("#model-download-cancel");
    this.retryButton = document.querySelector("#model-download-retry");
    this.cancelButton.addEventListener("click", () => this.cancel());
    this.retryButton.addEventListener("click", () => this.download());
  }
  get downloading() { return ["starting", "downloading", "verifying", "cancelling"].includes(this.status.state); }
  get loadingOnly() {
    return !this.requesting && !this.downloading && !this.requestError && !["error", "cancelled"].includes(this.status.state) && this.modelState === "loading";
  }
  get visible() {
    if (this.loadingOnly) return false;
    return this.requesting || this.downloading || Boolean(this.requestError) || ["error", "cancelled"].includes(this.status.state) || this.modelState !== "ready";
  }
  update(status) {
    if (status.revision < this.status.revision) return;
    if (status.revision > this.status.revision) this.requestError = "";
    this.status = status;
    this.render();
  }
  setModelState(state) { this.modelState = state; this.render(); }
  render() {
    const s = this.status;
    const percent = s.total ? Math.min(100, Math.floor(s.received / s.total * 100)) : 0;
    const totalMb = s.total > 100000 ? Math.round(s.total / 1000000) : (s.total || 477);
    const modelLabel = s.model_name ? `${s.model_name}` : "speech model";
    let text;
    if (this.requestError) text = this.requestError;
    else if (s.state === "starting" || this.requesting) text = `Starting ${modelLabel} download…`;
    else if (s.state === "downloading") text = `Downloading ${modelLabel} · ${percent}% (${totalMb} MB total)`;
    else if (s.state === "verifying") text = `Verifying ${modelLabel} integrity…`;
    else if (s.state === "cancelling") text = "Cancelling download…";
    else if (s.state === "cancelled") text = "Download cancelled. Partial data kept; retry to resume.";
    else if (s.state === "error") text = `Model setup failed: ${s.message}`;
    else if (this.modelState === "loading") text = "Loading speech model…";
    else if (this.modelState === "error") text = "Model failed to load. Check Processing and Model settings.";
    else if (s.state === "complete" && s.selected) text = "Model verified. Waiting for it to load…";
    else text = s.uses_default ? `Speech model required · download size ${totalMb} MB.` : "Selected model is not ready. Check Model settings.";
    this.label.hidden = !this.visible;
    this.label.textContent = text;
    this.label.title = text;
    if (this.footerStatus) {
      const showFooterDownload = this.requesting || this.downloading;
      const showFooter = showFooterDownload || this.loadingOnly;
      this.footerStatus.hidden = !showFooter;
      this.footerStatus.classList.toggle("downloading", showFooterDownload);
      this.footerStatus.textContent = showFooter ? text : "";
      this.footerStatus.title = showFooter ? text : "";
    }
    this.cancelButton.hidden = !this.downloading;
    this.cancelButton.disabled = ["verifying", "cancelling"].includes(s.state);
    this.retryButton.hidden = !this.visible || this.downloading || this.requesting || !s.uses_default || this.modelState === "loading" || (s.state === "complete" && this.modelState !== "error" && !this.requestError);
    this.retryButton.textContent = ["cancelled", "error"].includes(s.state) || this.requestError ? "Retry download" : "Download model";
    this.retryButton.disabled = !this.invoke;
    this.changed();
  }
  async refresh() {
    if (this.invoke) this.update(await this.invoke("model_download_status"));
  }
  async download() {
    if (!this.invoke || this.downloading || this.requesting) return;
    this.requesting = true;
    this.requestError = "";
    this.render();
    try {
      await this.before();
      await this.invoke("download_model");
      await this.refresh();
    } catch (error) {
      this.requestError = `Could not start model download: ${error}`;
      this.error(error);
    } finally { this.requesting = false; this.render(); }
  }
  async cancel() {
    try { await this.invoke("cancel_download"); await this.refresh(); }
    catch (error) { this.requestError = String(error); this.error(error); this.render(); }
  }
  startPolling() {
    this.timer = setInterval(() => this.refresh().catch(error => {
      this.requestError = `Could not refresh model setup: ${error}`;
      this.render();
    }), 1500);
    window.addEventListener("beforeunload", () => clearInterval(this.timer), { once: true });
  }
}
