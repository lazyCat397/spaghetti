# The `mat4` library

`mat4` builds 4x4 matrices: the transforms that place objects in a scene and the camera that looks at them. It is the library that the `gl` demos use for the camera and for each object's position. Matrices are values: you build them with functions and combine them with `mat4.multiply`.

```typescript
attach #mat4
```

## Creating matrices

Each function returns a new matrix:

```typescript
let nothing = mat4.identity()                // changes nothing
let moved = mat4.translate(1.0, 2.0, 3.0)   // moves by x, y, z
let turned = mat4.rotateY(0.5)              // turns around an axis, in radians
let lens = mat4.perspective(0.9, 640.0 / 480.0, 0.1, 100.0)
```

- `rotateX`, `rotateY` and `rotateZ` turn around their axis. The angle is in radians, and the rotation is right-handed.
- `perspective` makes distant things smaller. Its arguments are the vertical field of view in radians, the aspect ratio (width divided by height), and the near and far distances. Use the aspect of your window, so the picture is not stretched.

## Combining matrices

`mat4.multiply(a, b)` is `a * b`, and the order matters: `b` is applied to a point first, then `a`. Turning and then moving is not the same as moving and then turning:

```typescript
// the point (0, 0, 1) ends at (2, 0, 0): it turns first, then moves
let turnThenMove = mat4.multiply(mat4.translate(1.0, 0.0, 0.0), mat4.rotateY(1.5707963))

// the same point ends at (1, 0, -1): it moves first, then turns
let moveThenTurn = mat4.multiply(mat4.rotateY(1.5707963), mat4.translate(1.0, 0.0, 0.0))
```

To combine three or more, read the order from the right: `multiply(a, multiply(b, c))` applies `c` first, then `b`, then `a`.

## A camera and an object

A common setup is one `view` matrix for the camera and one `model` matrix for each object. The view moves the world so that the camera is at the origin. This is the camera from the textured sphere demo in [gl.md](gl.md), which orbits around the origin:

```typescript
// the camera: back by dist, tilted by pitch, turned by yaw
let view = mat4.multiply(
    mat4.translate(0.0, 0.0, -dist),
    mat4.multiply(mat4.rotateX(pitch), mat4.rotateY(yaw))
)

// the object: here, no movement
let model = mat4.identity()
```

Both go to the shader as `mat4` uniforms, together with the projection from `perspective`. In the shader, the final position is `proj * view * model * position`, which is the same order as the demos.

## Reading values

`mat4.at(m, i)` reads one element, from 0 to 15. The matrix is stored by columns, so the first four numbers are the first column, and the translation is in 12, 13 and 14:

```typescript
let moved = mat4.translate(1.0, 2.0, 3.0)
println("x:", mat4.at(moved, 12))   // 1.0
println("y:", mat4.at(moved, 13))   // 2.0
println("z:", mat4.at(moved, 14))   // 3.0
```

An index outside 0 to 15 is an error.

## Limits

- There are no `scale`, `inverse` or orthographic projection functions yet. A scale can be made by hand only if you read the elements, and there is no way to write them back.
- A `Mat4` cannot be written from a list of values: its contents are private to the library. Build matrices from the functions above.
- Angles are always in radians. Convert degrees with `degrees * 3.14159265 / 180.0`.
