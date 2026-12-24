const BASE_PATH = import.meta.env.BASE_URL;

export function BrandLogo({ decorative = false }: { decorative?: boolean }) {
  return (
    <span className="r3akt-logo">
      <img className="r3akt-logo-symbol" src={`${BASE_PATH}r3akt-symbol.png`} alt="" width={256} height={256} />
      <img className="r3akt-logo-wordmark" src={`${BASE_PATH}r3akt-wordmark.png`} alt={decorative ? "" : "R³AKT"} width={640} height={179} />
    </span>
  );
}
