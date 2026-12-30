// Daft names for everyone, so nobody has to use a real one, and what keeps names honest on screen.
const FIRST = 'Soggy Unsupervised Reluctant Suspicious Wobbly Overcooked Dramatic Sleepy Invisible Accidental Crunchy Majestic Slippery Nocturnal Confused Turbo Gentle Feral Sideways Damp Glorious Untied Nervous Velvet Haunted Lopsided Caffeinated Forgetful Mysterious Inflatable Discount Emergency Squeaky Philosophical Borrowed Ominous Fluffy Unlicensed Electric Rusty Bashful Overdue Wandering Backwards Sparkly Grumpy Professional Amateur Secondhand Elusive Bouncy Pickled Cosmic Tactical Lukewarm Loud Whispering Triangular Buttered Undercover Jolly Misplaced Heroic Tangled Ambitious Snoozing Clockwork Fuzzy Theatrical Upholstered Portable Magnetic Untrained Bewildered Decorative Rogue Marinated Hypothetical Spare Waterproof Freelance Ceremonial Galloping Folding Unexpected Crinkly'.split(' ')
const SECOND = 'Lantern Moose Toast Badger Teapot Waffle Penguin Trombone Cactus Noodle Biscuit Otter Umbrella Pigeon Turnip Walrus Accordion Pickle Llama Doorknob Sausage Hedgehog Kettle Pancake Lobster Bagpipe Mango Goblin Sofa Potato Ferret Crumpet Yak Spatula Gherkin Platypus Bucket Dumpling Goose Wardrobe Radish Kazoo Beetle Muffin Wizard Stapler Ostrich Pretzel Narwhal Trousers Cabbage Raccoon Tuba Custard Lamp Hamster Gravy Lampshade Squid Parsnip Bathtub Alpaca Crouton Banjo Mitten Newt Omelette Puddle Sprout Weasel Yoghurt Zeppelin Button Capybara Dishcloth Flamingo Gazebo Haddock Igloo Jellyfish Marmalade Nugget Pebble Snorkel Wombat Truffle Cabbage-Soup'.split(' ')
const TITLE = ['Baron von', 'Captain', 'Professor', 'Lord', 'Doctor', 'Admiral', 'Agent', 'Duke of', 'Count', 'Sir', 'Madame', 'Inspector']

const roll = n => { // an even pick from n
  const u = new Uint32Array(1), top = Math.floor(2 ** 32 / n) * n
  do crypto.getRandomValues(u); while (u[0] >= top)
  return u[0] % n
}
const one = list => list[roll(list.length)]

// Bidi controls, zero-width and other characters nobody can see.
const UNSEEN = /[\p{Cc}\p{Cf}\p{Cs}\p{Co}\p{Cn}\u2028\u2029\u034f\u115f\u1160\u17b4\u17b5\u180b-\u180f\u2800\u3164\ufe00-\ufe0f\uffa0\u{e0100}-\u{e01ef}]/gu
export const clean = text => String(text ?? '').replace(UNSEEN, '')
export const cleanName = text => clean(String(text ?? '').replace(/\s+/g, ' ')).trim().slice(0, 40).trim()
// Two names that come out the same here look alike.
export const fold = text => cleanName(cleanName(text).normalize('NFKD').replace(/\p{M}/gu, '')).toLowerCase()

export function randomName (taken = []) {
  const used = new Set(taken.map(fold))
  for (;;) {
    const kind = roll(6)
    const name = kind < 3 ? `${one(FIRST)} ${one(SECOND)}` : kind === 3 ? `${one(FIRST)} ${one(SECOND)} ${10 + roll(90)}` : `${one(TITLE)} ${one(SECOND)}`
    if (!used.has(fold(name))) return name
  }
}
export const sizes = [FIRST.length, SECOND.length] // for the test
