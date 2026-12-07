// Applies the saved theme and deck before the first paint (no flash).
(function () {
  var root = document.documentElement;
  var theme = null;
  var deck = null;
  try {
    theme = localStorage.getItem('nlh.theme');
    deck = localStorage.getItem('nlh.deck');
  } catch (e) {
    // Storage unavailable: follow the system.
  }
  if (theme !== 'light' && theme !== 'dark') {
    theme = window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
  }
  root.dataset.theme = theme;
  root.dataset.deck = deck === 'four' ? 'four' : 'two';
})();
