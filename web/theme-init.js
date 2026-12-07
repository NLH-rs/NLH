// Applies the saved theme, deck and felt before the first paint (no flash).
// Kept tiny and classic-script so it runs before the modules load.
(function () {
  var root = document.documentElement;
  function read(key) {
    try {
      return localStorage.getItem('nlh.' + key);
    } catch (e) {
      return null;
    }
  }
  var theme = read('theme');
  if (theme !== 'light' && theme !== 'dark') {
    theme = window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
  }
  var felt = read('felt');
  root.dataset.theme = theme;
  root.dataset.deck = read('deck') === 'four' ? 'four' : 'two';
  root.dataset.felt = ['emerald', 'sapphire', 'burgundy', 'graphite'].indexOf(felt) >= 0 ? felt : 'emerald';
})();
