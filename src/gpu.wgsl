// Tests a batch of velocities from every start pixel and keeps the best one.
// Each invocation reads one exposure at a time for the whole batch: neighbouring
// velocities fall on the same or on nearby pixels, which are then in the cache.
// Sums follow the order of the exposures, as on the CPU.

struct Params {
    w: u32,
    // Rows of data in this strip.
    rows: u32,
    frames: u32,
    velocities: u32,
    // First row of the dispatch, counted in the data and in the results.
    data_row: u32,
    best_row: u32,
    // First velocity of the batch.
    first: u32,
    min_lh: f32,
}

// LH and 1 + the velocity; 0 while nothing passed the threshold.
struct Best {
    lh: f32,
    velocity: u32,
}

const BATCH = 16u;

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> data: array<vec2<f32>>;
@group(0) @binding(2) var<storage, read> shifts: array<vec2<i32>>;
@group(0) @binding(3) var<storage, read_write> best: array<Best>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let slot = (id.y + p.best_row) * p.w + id.x;
    // The last groups stick out of the image.
    if id.x >= p.w || slot >= arrayLength(&best) {
        return;
    }
    let at = vec2<i32>(i32(id.x), i32(id.y + p.data_row));
    var sum: array<vec2<f32>, BATCH>;
    for (var i = 0u; i < p.frames; i++) {
        let image = i * p.rows * p.w;
        let row = i * p.velocities + p.first;
        for (var k = 0u; k < BATCH; k++) {
            // Negative positions become huge and fail the test too.
            let q = vec2<u32>(at + shifts[row + k]);
            if q.x < p.w && q.y < p.rows {
                sum[k] += data[image + q.y * p.w + q.x];
            }
        }
    }
    var b = best[slot];
    for (var k = 0u; k < BATCH; k++) {
        if sum[k].y > 0.0 {
            let lh = sum[k].x / sqrt(sum[k].y);
            if lh >= max(b.lh, p.min_lh) {
                b = Best(lh, p.first + k + 1u);
            }
        }
    }
    best[slot] = b;
}
