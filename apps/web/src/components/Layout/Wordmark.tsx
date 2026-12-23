const logo = new URL("../../../../../docs/brand/logo/svg/milestones-icon.svg", import.meta.url)
  .href;

export function Wordmark() {
  return (
    <div className="wordmark">
      <img src={logo} alt="" />
      Milestones
    </div>
  );
}
