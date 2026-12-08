// Applies the saved theme, deck and felt before the first paint (no flash).
// Kept tiny and classic-script so it runs before the modules load. A visitor
// who never chose gets the room's defaults from the cached `GET /v1/room`.
(function () {
  var root = document.documentElement;
  function read(key) {
    try {
      return localStorage.getItem('nlh.' + key);
    } catch (e) {
      return null;
    }
  }
  var roomTheme = {};
  try {
    roomTheme = (JSON.parse(read('room')) || {}).theme || {};
  } catch (e) {
    roomTheme = {};
  }
  var theme = read('theme');
  if (theme === null) theme = roomTheme['default'];
  if (theme !== 'light' && theme !== 'dark') {
    theme = window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
  }
  var felt = read('felt');
  if (felt === null) felt = roomTheme.felt;
  var felts = ['emerald', 'sapphire', 'burgundy', 'graphite', 'room'];
  root.dataset.theme = theme;
  root.dataset.deck = read('deck') === 'four' ? 'four' : 'two';
  root.dataset.felt = felts.indexOf(felt) >= 0 ? felt : 'emerald';
})();
