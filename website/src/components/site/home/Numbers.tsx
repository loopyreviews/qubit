// A row of figures, each with what it counts.
const figures = [
  { n: "27", label: "Kubernetes resource views" },
  { n: "120Hz", label: "Rendered on the GPU, natively" },
  { n: "4", label: "Ways to run the sync server" },
  { n: "0", label: "Bytes of plaintext on the server" },
];

export default function Numbers() {
  return (
    <section className="tile numbers" aria-label="Qubit in numbers">
      <dl>
        {figures.map((f) => (
          <div key={f.label}>
            <dt>{f.label}</dt>
            <dd>{f.n}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}
