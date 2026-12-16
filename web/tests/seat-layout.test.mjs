import assert from 'node:assert/strict';
import test from 'node:test';
import { layoutTable, seatOrder, seatTile } from '../js/poker/geometry.js';

test('every physical seat can be the sole hero without changing clockwise order', () => {
  for (let count = 2; count <= 9; count += 1) {
    const seats = Array.from({ length: count }, (_, i) => i);
    for (const viewer of seats) {
      const { order, hero } = seatOrder(seats, (seat) => seat === viewer);
      const layout = layoutTable(382, 640, count, { hero, corners: 52 });
      assert.deepEqual(order, seats.map((i) => (i + viewer) % count));
      assert.deepEqual(order.filter((_, slot) => layout.seats[slot].hero), [viewer]);
    }
  }
});

test('sparse seating and observers keep the board and felt in the same place', () => {
  const seats = [1, 4, 6, 8];
  const observer = seatOrder(seats, (seat) => seat === 7);
  const seated = seatOrder(seats, (seat) => seat === 6);
  assert.deepEqual(observer, { order: seats, hero: false });
  assert.deepEqual(seated, { order: [6, 8, 1, 4], hero: true });
  for (const [width, height] of [[312, 456], [430, 320], [1232, 700]]) {
    const watching = layoutTable(width, height, seats.length, { hero: observer.hero, corners: 52 });
    const playing = layoutTable(width, height, seats.length, { hero: seated.hero, corners: 52 });
    assert.deepEqual(watching.board, playing.board);
    assert.deepEqual(watching.felt, playing.felt);
    assert.ok(watching.seats.every((seat) => !seat.hero && seat.w === watching.seatW));
    assert.ok(playing.seats[0].w > watching.seats[0].w);
  }
});

const intersects = (a, b) => Math.abs(a.x - b.x) * 2 < a.w + b.w && Math.abs(a.y - b.y) * 2 < a.h + b.h;

test('reserved hero box stays clear of the board, other seats and stage edges', () => {
  for (const [width, height] of [[312, 456], [382, 732], [430, 320], [550, 365], [1232, 708]]) {
    for (let count = 2; count <= 9; count += 1) {
      const { seats: [hero, ...others], board } = layoutTable(width, height, count, { hero: true, corners: 52 });
      assert.ok(hero.y + hero.h / 2 <= height && hero.y - hero.h / 2 >= 0);
      assert.ok(hero.x + hero.w / 2 <= width && hero.x - hero.w / 2 >= 0);
      assert.ok(!intersects(hero, { ...board, w: board.width, h: board.height }));
      assert.ok(others.every((seat) => !intersects(hero, seat)));
      const dealer = { ...hero.button, w: 22, h: 22 };
      assert.ok([hero, ...others, { ...board, w: board.width, h: board.height }, { ...hero.bet, w: 80, h: 26 }].every((box) => !intersects(box, dealer)));
    }
  }
});

const VIEWPORTS = [[312, 456], [320, 568], [360, 640], [382, 732], [414, 896], [430, 320], [568, 320], [550, 365], [768, 1024], [1024, 768], [1232, 708], [1920, 1000]];
const box = ({ x, y, w, h }) => ({ x, y, w, h });
// Strictly overlapping by more than rounding noise.
const clash = (a, b) => Math.abs(a.x - b.x) * 2 < a.w + b.w - 0.01 && Math.abs(a.y - b.y) * 2 < a.h + b.h - 0.01;

test('video tiles never overlap each other, the board, the corner controls or the stage edge', () => {
  for (const [width, height] of VIEWPORTS) {
    for (let count = 2; count <= 10; count += 1) {
      for (const hero of [true, false]) {
        const corners = 52;
        const layout = layoutTable(width, height, count, { hero, corners });
        const tiles = layout.seats.map((seat, k) => ({ k, seat, tile: seatTile(seat) }));
        const where = `${width}x${height} seats=${count} hero=${hero}`;
        const board = { x: layout.board.x, y: layout.board.y - 13, w: layout.board.width, h: layout.board.height + 26 };
        const controls = [{ x: corners / 2, y: corners / 2, w: corners, h: corners }, { x: width - corners / 2, y: corners / 2, w: corners, h: corners }];
        for (const { k, seat, tile } of tiles) {
          const label = `${where} seat ${k}`;
          // Same aspect everywhere, a strip for the name below the picture, all within the seat's reserved box.
          assert.ok(Math.abs(tile.w / tile.h - 4 / 3) < 0.01 || seat.hero, `${label}: aspect`);
          assert.ok(tile.x - tile.w / 2 >= seat.x - seat.w / 2 - 0.01 && tile.x + tile.w / 2 <= seat.x + seat.w / 2 + 0.01, `${label}: inside seat (x)`);
          assert.ok(tile.y - tile.h / 2 >= seat.y - seat.h / 2 - 0.01 && tile.y + tile.h / 2 <= seat.y + seat.h / 2 + 0.01, `${label}: inside seat (y)`);
          assert.ok(tile.x - tile.w / 2 >= -0.01 && tile.x + tile.w / 2 <= width + 0.01, `${label}: stage (x)`);
          assert.ok(tile.y - tile.h / 2 >= -0.01 && tile.y + tile.h / 2 <= height + 0.01, `${label}: stage (y)`);
          assert.ok(!clash(tile, board), `${label}: board`);
          if (k > 0) assert.ok(controls.every((c) => !clash(tile, c)), `${label}: corner controls`);
          for (const other of tiles) if (other.k > k) assert.ok(!clash(tile, other.tile), `${label}: seat ${other.k}`);
        }
        // Whoever has a camera on, the hero's cards box stays clear too (the hero camera is inside the plate).
        const [first, ...rest] = layout.seats;
        assert.ok(rest.every((seat) => !clash(box(first), seat)), `${where}: hero box`);
      }
    }
  }
});

test('video tiles scale with the seat and keep one aspect ratio', () => {
  const small = seatTile(layoutTable(312, 456, 9, { corners: 52 }).seats[1]);
  const large = seatTile(layoutTable(1920, 1000, 9, { corners: 52 }).seats[1]);
  assert.ok(large.w > small.w);
  assert.ok(Math.abs(small.w / small.h - large.w / large.h) < 0.01);
});
