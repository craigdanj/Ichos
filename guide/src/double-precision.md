# Double precision

Some VST3 and CLAP hosts run in double precision (64-bit audio). Every Ichos
plugin works in them: the wrapper converts to and from `f32` around
`process`.

For DSP that benefits from 64-bit end to end, such as long feedback paths or
filters at very low frequencies, opt in and implement `process_f64`.
`Buffer<f64>` has the same methods as the `f32` one:

```rust,ignore
const DOUBLE_PRECISION: bool = true;

fn process_f64(&mut self, buffer: &mut Buffer<'_, '_, f64>, _: &mut ProcessContext) -> ProcessStatus {
    buffer.apply_gain(f64::from(db_to_gain(self.params.gain.value())));
    ProcessStatus::Normal
}
```

The host still decides: in a single-precision host, `process` runs instead,
so you need both. The sidechain input stays `f32`.
