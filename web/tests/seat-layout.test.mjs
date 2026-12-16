import assert from 'node:assert/strict';
import test from 'node:test';
import { layoutTable, seatOrder } from '../js/poker/geometry.js';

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
