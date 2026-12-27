// Mutes YouTube's video adverts and presses Skip as soon as there is one. Taking
// adverts out, or racing through them, gains nothing: YouTube then holds the
// video back for about as long, and sometimes longer. Written for Ferrite.
(() => {
  if (!/(^|\.)youtube(-nocookie)?\.com$/.test(location.hostname)) return;
  let quiet = null;
  const look = e => {
    const video = e.target;
    if (!(video instanceof HTMLVideoElement)) return;
    if (!video.closest(".ad-showing")) {
      if (quiet === video) { video.muted = false; quiet = null; }
      return;
    }
    if (!video.muted) { video.muted = true; quiet = video; }
    document.querySelector(".ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern")?.click();
  };
  // These don't bubble, but can be caught on their way down.
  for (const name of ["loadedmetadata", "playing", "timeupdate"]) document.addEventListener(name, look, true);
})();
