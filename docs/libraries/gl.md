# The `gl` library

`gl` draws 3D scenes with OpenGL 3.3. It opens a window, and gives you meshes, shaders, textures, input and a way to draw the scene at a small size and scale it up with sharp pixels. Matrices (the camera, the model transform) come from `#mat4`, see [mat4.md](mat4.md).

```typescript
attach #gl
```

<p align="center">
  <img src="images/gl-hero.png" alt="A 512 texture, drawn at the window's own resolution, with no look" width="600" /></p>

## Opening a window

`gl.window` takes its arguments by name, in any order. The loop runs while the window is open:

```typescript
attach #gl

let w = gl.window(width: 800, height: 600, title: "my scene")

while (w.open()) {
    let dt = w.nextFrame()     // presents the last frame, gives the seconds since the previous one

    w.clear(0.05, 0.05, 0.08, 1.0)
    // draw here
}

w.kill()
```

`w.nextFrame()` presents what was drawn since the last call and handles the window events. It returns the time in seconds, which is what you use to move things smoothly.

## Scene resolution and scaling

By default the scene is drawn at the size of the window. With `w.resolution`, it is drawn at a smaller size and scaled to the window. That is how you get big, blocky pixels without changing the rest of the code:

```typescript
let w = gl.window(width: 640, height: 480, title: "small scene")
w.resolution(width: 160, height: 120)
w.scaling(mode: "fit")
```

`w.scaling` decides how the small scene becomes the window:

- `"fit"` (default): the largest whole multiple of the scene that fits, centered, with a black border. Every pixel has the same size.
- `"nearest"`: fills the window, sharp pixels. The pixels can have different sizes when the window is not a multiple of the scene.
- `"linear"`: fills the window with smooth edges.

`w.resolution(width: 0, height: 0)` goes back to drawing at the size of the window.

<p align="center">
  <img src="images/gl-resolution.png" alt="The same sphere at 320x240, 160x120 and 80x60: the smaller the scene, the bigger the pixels" width="800" /></p>

<p align="center">
  <img src="images/gl-scaling-modes.png" alt="The same 160x120 scene scaled with fit, nearest and linear" width="800" /></p>

## Shaders

`w.program` compiles a vertex shader and a fragment shader. The sources are text, and the names of the inputs are fixed by the mesh:

| Input | Size | Where it comes from |
|---|---|---|
| `position` | vec3 | every vertex |
| `normal` | vec3 | every vertex |
| `uv` | vec2 | every vertex |
| `color` | vec3 | every vertex |

The uniforms are the values you send with `w.draw`. The struct you pass must have the same names and types as the `uniform` lines of the shaders:

```typescript
struct Uniforms {
    model: Mat4,
    view: Mat4,
    proj: Mat4
}

let shader = w.program(vs, fs)
w.draw(shader, cube, Uniforms { model: model, view: view, proj: proj })
```

## Looks

A look changes the shaders when they are compiled, without changing their source. `w.programLook` takes the same sources as `w.program`, and a `Look`:

```typescript
let shader = w.programLook(vs, fs, Look { colorBits: 4 })
```

A `Look` has four fields. Each one has a default, so you only write the ones you change:

| Field | Default | What it does |
|---|---|---|
| `snap` | `true` | rounds the vertices onto a grid, so the geometry jitters |
| `affine` | `true` | textures are not corrected for perspective, so they warp |
| `colorBits` | `5` | bits per color channel, from 0 (off) to 8 |
| `grid` | `0` | the size of the snap grid in pixels. `0` uses the scene size |

`gl.lookPsx()` is the look with all the defaults. `gl.lookClean()` turns everything off:

```typescript
let retro = w.programLook(vs, fs, gl.lookPsx())
let plain = w.programLook(vs, fs, gl.lookClean())
let chunky = w.programLook(vs, fs, Look { grid: 40 })
```

<p align="center">
  <img src="images/gl-looks.png" alt="Four looks: clean, the default look, 3 bits per channel, and a snap grid of 24 pixels" width="800" /></p>

## Meshes and textures

`gl.cubeData()` and `gl.sphereData` return the geometry. `w.mesh` uploads it to the GPU:

```typescript
let cube = w.mesh(gl.cubeData())
let ball = w.mesh(gl.sphereData(radius: 1.0, slices: 48, stacks: 24))
```

`w.texture` loads a PNG with sharp pixels, the look of old games. `w.textureSmooth` blends the neighbouring pixels. The path is relative to the `.spg` file:

```typescript
let tex = w.texture("textures/horror_stone_128.png")
```

A texture is a value in the uniforms, like any other. In the shader it is a `sampler2D`.

<p align="center">
  <img src="images/gl-texture-size.png" alt="The same sphere with a 512, a 128 and a 64 texture" width="800" /></p>

## Input and time

```typescript
let dt = w.nextFrame()

if (w.keyDown("left")) { angle -= speed * dt }
if (w.keyPressed("space")) { spin = !spin }
if (w.mouseDown("left")) { yaw += w.mouseDX() * 0.01 }
dist -= w.scroll() * 0.3
```

- `keyDown` is true while the key is held. `keyPressed` is true only on the frame where it went down.
- Keys: letters (lowercase), `left`, `right`, `up`, `down`, `space`, `escape`, `enter`, `tab`, `shift`.
- `mouseDown` takes `"left"`, `"right"` or `"middle"`.
- `mouseDX` and `mouseDY` give the movement since the last frame, in pixels. `scroll` gives the wheel, in lines: positive is up.

## Screenshots

`w.screenshot` saves the window as a PNG, at the size of the window and exactly as it is shown. The path is relative to the `.spg` file. Call it after the draw of the frame and before `w.nextFrame`:

```typescript
w.clear(0.05, 0.05, 0.08, 1.0)
w.draw(shader, mesh, Uniforms { model: mat4.identity(), view: view, proj: proj })
w.screenshot("frame.png")
```

With a scene set by `w.resolution`, the scene is scaled into the window first, so the file shows the same thing the window shows. A path in a folder that does not exist is an error.

## Full demos

### Textured sphere with an orbit camera

Drag with the left mouse button to turn the camera, scroll to zoom, press escape to quit. The sphere is textured, drawn at 160x120 and scaled to a 640x480 window, with the default look:

```typescript
attach #gl
attach #mat4

struct Uniforms {
    model: Mat4,
    view: Mat4,
    proj: Mat4,
    lightDir: array<f64>,
    ambient: f64,
    tex: Texture
}

let w = gl.window(width: 640, height: 480, title: "orbit sphere")
w.resolution(width: 160, height: 120)
w.scaling(mode: "fit")

let vs: string =
"#version 330 core
in vec3 position;
in vec3 normal;
in vec2 uv;
in vec3 color;
uniform mat4 model;
uniform mat4 view;
uniform mat4 proj;
out vec3 vNormal;
out vec2 vUv;

void main() {
    gl_Position = proj * view * model * vec4(position, 1.0);
    vNormal = normal;
    vUv = uv;
}"

let fs: string =
"#version 330 core
in vec3 vNormal;
in vec2 vUv;
uniform vec3 lightDir;
uniform float ambient;
uniform sampler2D tex;
out vec4 fragColor;

void main() {
    vec4 base = texture(tex, vUv);
    float diffuse = max(dot(normalize(vNormal), normalize(lightDir)), 0.0);
    fragColor = vec4(base.rgb * (ambient + diffuse), 1.0);
}"

let shader = w.programLook(vs, fs, gl.lookPsx())
let mesh = w.mesh(gl.sphereData(radius: 1.0, slices: 48, stacks: 24))
let tex = w.texture("textures/horror_stone_128.png")

let proj = mat4.perspective(0.9, 640.0 / 480.0, 0.1, 100.0)

let yaw: f64 = 0.0
let pitch: f64 = 0.3
let dist: f64 = 4.0
let running: bool = true

while (running && w.open()) {
    let dt = w.nextFrame()

    if (w.keyDown("escape")) {
        running = false
    }

    if (w.mouseDown("left")) {
        yaw += w.mouseDX().float() * 0.01
        pitch += w.mouseDY().float() * 0.01
    }
    if (pitch > 1.5) { pitch = 1.5 }
    if (pitch < -1.5) { pitch = -1.5 }

    dist -= w.scroll() * 0.3
    if (dist < 1.5) { dist = 1.5 }
    if (dist > 12.0) { dist = 12.0 }

    let view = mat4.multiply(
        mat4.translate(0.0, 0.0, -dist),
        mat4.multiply(mat4.rotateX(pitch), mat4.rotateY(yaw))
    )

    w.clear(0.05, 0.05, 0.08, 1.0)
    w.draw(shader, mesh, Uniforms {
        model: mat4.identity(),
        view: view,
        proj: proj,
        lightDir: [1.0, 1.0, 1.0],
        ambient: 0.25,
        tex: tex
    })
}

{tex, w}.kill()
```

### Spinning cube you can turn

The arrow keys turn the cube, space stops or resumes the spin, `r` goes back to the start. It uses no texture, only the colors of the mesh:

```typescript
attach #gl
attach #mat4

struct Uniforms { model: Mat4, view: Mat4, proj: Mat4 }

let w = gl.window(width: 800, height: 600, title: "cube")

let vs: string =
"#version 330 core
in vec3 position;
in vec3 color;
uniform mat4 model;
uniform mat4 view;
uniform mat4 proj;
out vec3 vColor;

void main() {
    gl_Position = proj * view * model * vec4(position, 1.0);
    vColor = color;
}"
let fs: string =
"#version 330 core
in vec3 vColor;
out vec4 fragColor;

void main() {
    fragColor = vec4(vColor, 1.0);
}"
let shader = w.program(vs, fs)
let cube = w.mesh(gl.cubeData())

let proj = mat4.perspective(0.9, 800.0 / 600.0, 0.1, 100.0)
let view = mat4.translate(0.0, 0.0, -5.0)

let angleX: float = 0.3
let angleY: float = 0.0
let spin: bool = true
let speed: float = 2.0
let running: bool = true

while (running && w.open()) {
    let dt = w.nextFrame()

    if (w.keyDown("escape")) { running = false }
    if (w.keyPressed("space")) { spin = !spin }
    if (w.keyDown("r")) {
        angleX = 0.3
        angleY = 0.0
    }

    if (w.keyDown("left")) { angleY -= speed * dt }
    if (w.keyDown("right")) { angleY += speed * dt }
    if (w.keyDown("up")) { angleX -= speed * dt }
    if (w.keyDown("down")) { angleX += speed * dt }
    if (spin) { angleY += dt }

    w.clear(0.05, 0.05, 0.08, 1.0)
    let model = mat4.multiply(mat4.rotateX(angleX), mat4.rotateY(angleY))
    w.draw(shader, cube, Uniforms { model: model, view: view, proj: proj })
}

w.kill()
```

## Limits

- There is one scene target. `w.resolution` applies to the whole window, and there is no way yet to draw into several targets.
- While a resolution is set, `w.pixel` reads the scene, not the window.
- The snap grid of a look is taken when the shader is compiled. Set `w.resolution` before `w.programLook`, or give the look a `grid`.
- A shader has one `void main()`. For `colorBits`, the fragment shader also needs one `out vec4` output.
- The resolution goes up to 4096 pixels on each side.
