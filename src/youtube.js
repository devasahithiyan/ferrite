// Hides and mutes YouTube's video adverts, and ends each as soon as it may be
// skipped. Taking adverts out gains nothing: YouTube's servers then hold the
// video back for about as long, and sometimes longer. Written for Ferrite.
(() => {
  if (!/(^|\.)youtube(-nocookie)?\.com$/.test(location.hostname)) return;
  const SKIP = ".ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern";
  let quiet = null, pressed = 0;

  // Shown by the style below for exactly as long as an advert is on.
  const cover = player => {
    if (player.querySelector(":scope > .ferrite-cover")) return;
    const style = document.createElement("style");
    style.textContent = `.ferrite-cover{display:none;position:absolute;inset:0;z-index:2000;background:#000;color:#aaa;
      font:15px -apple-system,sans-serif;align-items:center;justify-content:center}
      .ad-showing>.ferrite-cover{display:flex}`;
    const text = document.createElement("div");
    text.className = "ferrite-cover";
    text.textContent = "Skipping an ad…";
    text.append(style);
    player.append(text);
  };

  const look = e => {
    const video = e.target;
    if (!(video instanceof HTMLVideoElement)) return;
    const player = video.closest(".html5-video-player");
    if (!player) return;
    cover(player);
    if (!player.classList.contains("ad-showing")) {
      if (quiet === video) { video.muted = false; quiet = null; }
      pressed = 0;
      return;
    }
    if (!video.muted) { video.muted = true; quiet = video; }
    // The ad lists hide what's around this button, so its size says nothing.
    const skip = [...player.querySelectorAll(SKIP)].find(b => getComputedStyle(b).display !== "none");
    // Adverts this long can always be skipped, whatever the button is called.
    if (!skip && !(video.duration > 30 && video.currentTime > 6)) return;
    // YouTube may ignore a press that isn't the user's. Going to the end is the same.
    if (!pressed) { pressed = performance.now(); skip?.click(); }
    else if (performance.now() - pressed > 400 && Number.isFinite(video.duration)) video.currentTime = video.duration;
  };
  // These don't bubble, but can be caught on their way down.
  for (const name of ["loadstart", "loadedmetadata", "playing", "timeupdate"]) document.addEventListener(name, look, true);
})();
