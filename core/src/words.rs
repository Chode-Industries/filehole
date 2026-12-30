//! The 1024 easy words for the code people read to each other at the door. The same list, in the same order, as web/words.js.

pub fn word(i: usize) -> &'static str { WORDS.split_ascii_whitespace().nth(i % 1024).unwrap_or("") }

const WORDS: &str = "\
acorn actor adult agent alarm album alley almond alpaca amber anchor angel animal ankle answer antelope anthem apple apricot apron arcade arch arena \
armor arrow artist atlas attic august aunt autumn avocado award awning axle baboon baby bacon badge badger bagel baker balcony ball ballad balloon \
bamboo banana band banjo bank banner barber bark barley barn barrel basil basin basket bassoon bath battery beach beacon bead beaker beanbag beard \
beaver bed beef beehive beetle bell bench berry bicycle birch bird biscuit bison blanket blender blizzard blossom blouse blue blueberry board boat \
bobcat bolt bone bonfire bonnet book bookcase boot border bottle boulder bouquet bowl box bracelet bramble branch brass bread breeze brick bridge \
broccoli broom brother brown brush bubble bucket buckle buffalo bugle bumper bungalow bunny burger bus bush butter buttercup butterfly button buzzard \
cabbage cabin cabinet cable cactus cake calendar camel camera camp canal candle candy canoe canvas canyon cape captain caramel caravan carbon card \
cargo carnation carnival carpet carrot cart cartoon castle catfish cattle cave ceiling celery cello cement center cereal chain chair chalk champion \
channel chapel charcoal cheese cheetah cherry chess chest chestnut chicken chimney chin chipmunk chocolate church cider cinema cinnamon circle circus \
city clam clarinet clay cliff clock closet cloth cloud clover clown coach coal coast coat cobbler cobweb cocoa coconut coffee coin collar comb comet \
comic compass concert cookie copper coral corduroy corn corner cottage cotton couch country cousin cowboy coyote crab cracker cradle cranberry crane \
crayon cream creek crescent cricket crocodile crocus crown cruiser crumb crystal cube cucumber cup cupboard cupcake curtain cushion custard cymbal \
daisy dancer dandelion dawn deer denim dentist desert desk dessert diamond diary dice diesel dinner dinosaur diver doctor dollar dolphin domino donkey \
donut door dove dragon dragonfly drawer dream dress drill drizzle drum duck dumpling dune dust eagle earth easel echo eclipse eel egg eggplant elbow \
elephant elevator elk elm ember emerald engine envelope eraser evening fabric factory falcon family farmer fawn feather fence fern ferry fiddle field \
fig finger fire firefly fireplace fish flag flame flamingo flannel flask flea flour flower flute foam fog folder football forest fork fossil fountain \
fox frame freckle freezer friday friend frog frost fruit fudge funnel galaxy gallery garage garden garlic gate gazelle gecko gem giant ginger giraffe \
glacier glass glider globe glove glue goat goblet gold goldfish golf gondola goose gorilla granite grape graph grass gravel gravy green grill grocery \
guitar gull gumdrop guppy hail hair hallway hammer hammock hamster handle harbor harmonica harp hat hawk hay hazel hazelnut heart hedge hedgehog \
helmet hen herb heron hill hippo hockey holiday honey hood hook horizon horn horse hospital hotel house hummus hurricane husky hut iceberg icicle \
igloo iguana indigo ink insect iris iron island ivory ivy jacket jaguar jam january jar jasmine jeans jelly jellyfish jersey jewel jigsaw jockey \
juggler juice jukebox july jumper june jungle juniper kangaroo kayak kernel ketchup kettle keyboard king kingdom kitchen kite kitten kiwi knee knight \
knot koala lace ladder ladle lady ladybug lagoon lake lamb lamp lantern laptop lasagna laundry lava lavender lawn leaf leather lemon lemonade lemur \
lentil leopard letter lettuce library lilac lily lime limestone linen lion lizard llama lobster locket log lollipop lotus lunch lynx macaroni magnet \
magpie mailbox mallet mammoth mandolin mango maple marble march margin marigold marina market marmalade marsh mask mattress meadow meatball medal \
meerkat melon menu mermaid metal meteor midnight milk mill mineral mint mirror mitten model mole monday money monkey moon moonlight moose morning \
mosaic mosquito moss moth motor mountain mouse mouth movie muffin mug mule museum mushroom music mustard nail napkin narwhal navy necklace nectarine \
needle nephew nest nickel niece night noodle north notebook november nugget nurse nutmeg oak oar oasis oatmeal ocean october octopus office olive \
omelet onion opal opera orange orangutan orbit orchard orchid organ origami ostrich otter oven owl oyster paddle page paint pajamas palace palm pan \
pancake panda panther papaya paper parachute parade park parrot parsley partridge pasta pastry path patio peach peacock peanut pear pearl pebble pecan \
pedal pelican pen pencil penguin penny pepper perfume periscope piano pickle picnic picture pie pigeon pillow pilot pine pineapple pinecone pink \
pioneer pipe pirate pistachio pizza planet plank plate platypus plum plumber pocket poet polar police pond pony popcorn poppy porch porcupine porridge \
postcard potato pottery powder prairie present pretzel prince princess printer prism pudding puddle puffin pumpkin puppet puppy purple purse puzzle \
pyramid quail quarry quartz queen quicksand quilt quiver rabbit raccoon radar radio radish raft rain rainbow raisin rake ranch raspberry raven ravioli \
recipe record reindeer rhubarb ribbon rice riddle ring river road robin robot rocket roof rooster root rope rose rosemary rowboat ruby rug ruler \
saddle safari saffron sail sailor salad salmon salt sand sandal sandwich sapphire sardine satin saturday sauce sausage saxophone scarf school scissors \
scooter sea seahorse seal seaweed secret seed shadow shampoo shark sheep shelf shell sheriff ship shirt shoe shoelace shore shoulder shovel shower \
shrimp silk silver singer sink sister skate skirt sky sled sleeve slipper sloth snail snow snowflake snowman soap soccer sock sofa soldier song soup \
south spaceship spaghetti spark sparrow spider spinach spiral spoon spring sprout squash squid squirrel stable stadium stairs stamp star starfish \
station statue steam steel stew stingray stone stool storm story stove straw stream street string studio submarine subway sugar suit suitcase summer \
sun sunday sundial sunflower sunset surfer swallow swamp swan sweater swing syrup table taco tadpole tailor tangerine tape tapestry taxi tea teacher \
teacup teapot teddy telescope temple tennis tent theater thimble thistle thread throne thumb thunder thursday ticket tiger tile timber toad toadstool \
toast toaster toffee tomato tooth torch tornado tortoise toucan towel tower town toy tractor train treasure tree treehouse triangle trombone trophy \
trout truck trumpet trunk tuba tuesday tulip tuna tunnel turkey turnip turquoise turtle twig umbrella uncle unicorn uniform vacuum valley vanilla vase \
vegetable velvet vest village vine vinegar violet violin volcano voyage waffle wagon waiter wall wallet walnut walrus wardrobe wasp watch water \
waterfall wave wax weasel weather wednesday weekend whale wheat wheel whisker whistle willow windmill window wing winter wizard wolf wombat wood \
woodland wool world wreath wren wrist yard yarn yellow yogurt zebra zeppelin zipper zucchini";

#[cfg(test)]
mod tests {
    #[test]
    fn same_list_as_the_page() {
        let js = include_str!("../tests/lists/words.js");
        let list: Vec<_> = js.split('`').nth(1).unwrap().split_whitespace().collect();
        assert_eq!(list.len(), 1024);
        assert_eq!(list, super::WORDS.split_ascii_whitespace().collect::<Vec<_>>());
    }
}
