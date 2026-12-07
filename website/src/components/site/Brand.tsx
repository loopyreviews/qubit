// The mark and wordmark, linking home.
export default function Brand() {
  return (
    <a className="brand" href="/" aria-label="Qubit home">
      <svg className="mark" aria-hidden="true">
        <use href="#mark" />
      </svg>
      <svg className="wordmark" aria-hidden="true">
        <use href="#wordmark" />
      </svg>
    </a>
  );
}
