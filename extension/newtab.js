(() => {
  const form = document.getElementById("search-form");
  const input = document.getElementById("search-input");
  if (!form || !input) return;

  form.addEventListener("submit", (e) => {
    e.preventDefault();
    const raw = input.value.trim();
    if (!raw) return;

    const hasScheme = /^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(raw);
    const looksLikeHost = /^[^\s]+\.[^\s]{2,}(\/.*)?$/.test(raw) && !raw.includes(" ");

    if (hasScheme) {
      window.location.href = raw;
    } else if (looksLikeHost) {
      window.location.href = "https://" + raw;
    } else {
      window.location.href = "https://www.google.com/search?q=" + encodeURIComponent(raw);
    }
  });
})();
