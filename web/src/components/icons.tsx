/** The product icon set the session-row menu and turn-tail actions use
 * (W6-c; transcribed from dsh `ui-primitives/icons/index.tsx` with the
 * strokes and viewBoxes preserved verbatim).
 *
 * Only the nine glyphs this slice renders are carried: the fork branch, copy,
 * edit, archive/unarchive, pin outline/fill, and the check a selected row
 * shows. Color rides `currentColor`; the size stays a prop, as in dsh.
 *
 * The project has no CSS-module or `clsx` dependency, so `className` is
 * forwarded verbatim and omitted from the markup when absent.
 */

/** Shared props for every icon component. */
export interface IconProps {
  /** Square edge in px; defaults to the glyph's own drawn size. */
  readonly size?: number
  /** Extra class for layout placement; color rides `currentColor`. */
  readonly className?: string
}

interface WeightedIconProps extends IconProps {
  readonly strokeWidth: number
}

/** The regular stroke width the product icon set uses. */
const ICON_REGULAR_STROKE = 1

function IconBranchOutline({
  size = 16, className, strokeWidth,
}: WeightedIconProps): JSX.Element {
  return (
    <svg
      width={size}
      height={size}
      className={className}
      viewBox="0 0 16 16"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      strokeWidth={strokeWidth}
    >
      <path d="M1.01503 8.0001L5.6964 8.0001C6.41913 8.0001 6.78049 8.0001 7.12115 7.91951C7.4232 7.84804 7.71233 7.73014 7.97821 7.57C8.27809 7.38939 8.5364 7.13669 9.05303 6.63129L11.3281 4.40564" stroke="currentColor" />
      <path d="M1.01221 7.9999L5.6964 7.9999C6.41913 7.9999 6.78049 7.9999 7.12115 8.08049C7.4232 8.15196 7.71233 8.26986 7.97821 8.43C8.27809 8.61061 8.5364 8.86331 9.05303 9.36871L11.3281 11.5944" stroke="currentColor" />
      <circle cx="12.4502" cy="3.3079" r="1.56962" stroke="currentColor" />
      <circle cx="12.4502" cy="12.6921" r="1.56962" stroke="currentColor" />
    </svg>
  )
}

function IconCopyOutline({
  size = 16, className, strokeWidth,
}: WeightedIconProps): JSX.Element {
  return (
    <svg
      width={size}
      height={size}
      className={className}
      viewBox="0 0 16 16"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      strokeWidth={strokeWidth}
    >
      <rect x="1.52075" y="4.07373" width="10.3932" height="10.3932" rx="2" stroke="currentColor" />
      <path d="M11.9792 1.53296C13.36 1.53296 14.4792 2.65225 14.4792 4.03296V9.42847C14.4792 10.3756 13.9521 11.1987 13.1755 11.6228V10.3298C13.3652 10.0787 13.4792 9.7674 13.4792 9.42847V4.03296C13.4792 3.20453 12.8077 2.53296 11.9792 2.53296H6.58374C6.27966 2.53301 5.99684 2.6235 5.7605 2.77905H4.42358C4.85652 2.03463 5.66056 1.53304 6.58374 1.53296H11.9792Z" fill="currentColor" />
    </svg>
  )
}

function IconEditOutline({
  size = 16, className, strokeWidth,
}: WeightedIconProps): JSX.Element {
  return (
    <svg
      width={size}
      height={size}
      className={className}
      viewBox="0 0 16 16"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      strokeWidth={strokeWidth}
    >
      <path d="M8.85596 2.69971H4.19971C3.37141 2.69971 2.69992 3.37146 2.69971 4.19971V11.8003C2.69992 12.6285 3.37141 13.3003 4.19971 13.3003H11.8003C12.6283 13.2999 13.3001 12.6283 13.3003 11.8003V7.89893H14.3003V11.8003C14.3001 13.1806 13.1806 14.2999 11.8003 14.3003H4.19971C2.81913 14.3003 1.69992 13.1808 1.69971 11.8003V4.19971C1.69992 2.81918 2.81913 1.69971 4.19971 1.69971H8.85596V2.69971Z" fill="currentColor" />
      <path d="M7.7849 8.23878L13.888 2.13574" stroke="currentColor" />
    </svg>
  )
}

function IconArchiveOutline({
  size = 20, className, strokeWidth,
}: WeightedIconProps): JSX.Element {
  return (
    <svg
      width={size}
      height={size}
      className={className}
      viewBox="0 0 16 16"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      strokeWidth={strokeWidth}
    >
      <path d="M13.5 2.5H2.5C1.94772 2.5 1.5 2.94772 1.5 3.5V4.5C1.5 5.05228 1.94772 5.5 2.5 5.5H13.5C14.0523 5.5 14.5 5.05228 14.5 4.5V3.5C14.5 2.94772 14.0523 2.5 13.5 2.5Z" stroke="currentColor" />
      <path d="M2.5 5.5V13.5C2.5 13.7652 2.60536 14.0196 2.79289 14.2071C2.98043 14.3946 3.23478 14.5 3.5 14.5H12.5C12.7652 14.5 13.0196 14.3946 13.2071 14.2071C13.3946 14.0196 13.5 13.7652 13.5 13.5V5.5" stroke="currentColor" />
      <path d="M6.5 9.5H9.5" stroke="currentColor" />
    </svg>
  )
}

function IconUnarchiveOutline({
  size = 20, className, strokeWidth,
}: WeightedIconProps): JSX.Element {
  return (
    <svg
      width={size}
      height={size}
      className={className}
      viewBox="0 0 20 20"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      strokeWidth={strokeWidth}
    >
      <path
        fillRule="evenodd"
        clipRule="evenodd"
        d="M15.8659 2.05975C17.2603 2.05995 18.3913 3.19096 18.3914 4.58527V5.4874C18.3914 6.02747 18.2192 6.52672 17.9303 6.93735C17.9336 6.96524 17.9388 6.99318 17.9388 7.02195V12.8884C17.9388 13.6345 17.9395 14.2379 17.8996 14.7254C17.8642 15.1593 17.7936 15.5499 17.6373 15.9141L17.5654 16.0685C17.278 16.6328 16.8405 17.1046 16.3038 17.434L16.0679 17.5661C15.66 17.7739 15.2196 17.8598 14.7237 17.9003C14.2362 17.9401 13.6327 17.9405 12.8867 17.9405H7.11122C6.36511 17.9405 5.76171 17.9401 5.27418 17.9003C4.84051 17.8649 4.44949 17.7952 4.08545 17.6391L3.93104 17.5661C3.36673 17.2785 2.89392 16.8414 2.56465 16.3044L2.43245 16.0685C2.22473 15.6608 2.13878 15.2211 2.09825 14.7254C2.05841 14.2379 2.05912 13.6345 2.05912 12.8884V7.02195C2.05912 6.99284 2.06422 6.96449 2.06758 6.93629C1.77931 6.52592 1.60858 6.02687 1.60858 5.4874V4.58527C1.60876 3.19084 2.73962 2.05975 4.1341 2.05975H15.8659ZM16.4984 7.92936C16.296 7.98169 16.0847 8.01288 15.8659 8.01291H4.1341C3.91478 8.01291 3.70246 7.98194 3.49955 7.92936V12.8884C3.49955 13.6582 3.50053 14.1927 3.53445 14.608C3.56769 15.0146 3.62923 15.244 3.71635 15.415L3.7925 15.5514C3.98339 15.8627 4.25749 16.1165 4.58464 16.2833L4.72529 16.3435C4.88095 16.3993 5.08638 16.4402 5.39158 16.4651C5.80685 16.4991 6.34138 16.5001 7.11122 16.5001H12.8867C13.6564 16.5001 14.1911 16.499 14.6063 16.4651C15.0128 16.432 15.2423 16.3703 15.4133 16.2833L15.5508 16.2061C15.8618 16.0152 16.116 15.7419 16.2827 15.415L16.3429 15.2732C16.3985 15.1177 16.4396 14.9128 16.4645 14.608C16.4985 14.1927 16.4984 13.6583 16.4984 12.8884V7.92936ZM4.1341 3.50019C3.53511 3.50019 3.0492 3.98631 3.04902 4.58527V5.4874C3.04902 6.08649 3.535 6.57248 4.1341 6.57248H15.8659C16.4648 6.57228 16.951 6.08638 16.951 5.4874V4.58527C16.9509 3.98644 16.4647 3.50038 15.8659 3.50019H4.1341Z"
        fill="currentColor"
      />
      <path d="M10 14.1V10.1M7.85 12.05L10 9.9L12.15 12.05" stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

function IconPinOutline({
  size = 16, className, strokeWidth,
}: WeightedIconProps): JSX.Element {
  return (
    <svg
      width={size}
      height={size}
      className={className}
      viewBox="0 0 16 16"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      strokeWidth={strokeWidth}
    >
      <path d="M9.96976 1.70572L13.1554 3.93629L10.9019 8.12317L11.5158 11.605L10.7192 12.7427L2.52767 7.00693L3.3243 5.86922L6.80612 5.25528L9.96976 1.70572Z" stroke="currentColor" strokeLinejoin="round" />
      <path d="M6.05285 9.47511C6.27284 9.16094 6.70586 9.08458 7.02003 9.30457C7.3342 9.52455 7.41055 9.95757 7.19057 10.2717L3.98587 14.4708L3.21223 13.9291L6.05285 9.47511Z" fill="currentColor" />
    </svg>
  )
}

function IconPinFill({
  size = 16, className, strokeWidth,
}: WeightedIconProps): JSX.Element {
  return (
    <svg
      width={size}
      height={size}
      className={className}
      viewBox="0 0 16 16"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      strokeWidth={strokeWidth}
    >
      <path d="M9.96976 1.70572L13.1554 3.93629L10.9019 8.12317L11.5158 11.605L10.7192 12.7427L2.52767 7.00693L3.3243 5.86922L6.80612 5.25528L9.96976 1.70572Z" fill="currentColor" stroke="currentColor" strokeLinejoin="round" />
      <path d="M6.05285 9.47511C6.27284 9.16094 6.70586 9.08458 7.02003 9.30457C7.3342 9.52455 7.41055 9.95757 7.19057 10.2717L3.98587 14.4708L3.21223 13.9291L6.05285 9.47511Z" fill="currentColor" />
    </svg>
  )
}

function IconEllipsisOutline({
  size = 16, className, strokeWidth,
}: WeightedIconProps): JSX.Element {
  return (
    <svg
      width={size}
      height={size}
      className={className}
      viewBox="0 0 16 16"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      strokeWidth={strokeWidth}
    >
      <path d="M3 9C3.55228 9 4 8.55228 4 8C4 7.44772 3.55228 7 3 7C2.44772 7 2 7.44772 2 8C2 8.55228 2.44772 9 3 9Z" fill="currentColor" />
      <path d="M8 9C8.55228 9 9 8.55228 9 8C9 7.44772 8.55228 7 8 7C7.44772 7 7 7.44772 7 8C7 8.55228 7.44772 9 8 9Z" fill="currentColor" />
      <path d="M13 9C13.5523 9 14 8.55228 14 8C14 7.44772 13.5523 7 13 7C12.4477 7 12 7.44772 12 8C12 8.55228 12.4477 9 13 9Z" fill="currentColor" />
    </svg>
  )
}

function IconCheckOutline({
  size = 16, className, strokeWidth,
}: WeightedIconProps): JSX.Element {
  return (
    <svg
      width={size}
      height={size}
      className={className}
      viewBox="0 0 16 16"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      strokeWidth={strokeWidth}
    >
      <path d="M2.25 8.5L5.49732 11.7473C5.90519 12.1552 6.57263 12.1344 6.95426 11.7018L13.75 4" stroke="currentColor" />
    </svg>
  )
}

/** Regular branch icon (the session fork action). */
export function IconBranchOutlineRegular(props: IconProps): JSX.Element {
  return <IconBranchOutline {...props} strokeWidth={ICON_REGULAR_STROKE} />
}

/** Regular copy icon (the copy-Session-ID action). */
export function IconCopyOutlineRegular(props: IconProps): JSX.Element {
  return <IconCopyOutline {...props} strokeWidth={ICON_REGULAR_STROKE} />
}

/** Regular edit icon (the rename action). */
export function IconEditOutlineRegular(props: IconProps): JSX.Element {
  return <IconEditOutline {...props} strokeWidth={ICON_REGULAR_STROKE} />
}

/** Regular archive icon. */
export function IconArchiveOutlineRegular(props: IconProps): JSX.Element {
  return <IconArchiveOutline {...props} strokeWidth={ICON_REGULAR_STROKE} />
}

/** Regular unarchive icon. */
export function IconUnarchiveOutlineRegular(props: IconProps): JSX.Element {
  return <IconUnarchiveOutline {...props} strokeWidth={ICON_REGULAR_STROKE} />
}

/** Regular outline pin (an unpinned row). */
export function IconPinOutlineRegular(props: IconProps): JSX.Element {
  return <IconPinOutline {...props} strokeWidth={ICON_REGULAR_STROKE} />
}

/** Regular filled pin (a pinned row). */
export function IconPinFillRegular(props: IconProps): JSX.Element {
  return <IconPinFill {...props} strokeWidth={ICON_REGULAR_STROKE} />
}

/** Regular check (the selected-row marker). */
export function IconCheckOutlineRegular(props: IconProps): JSX.Element {
  return <IconCheckOutline {...props} strokeWidth={ICON_REGULAR_STROKE} />
}

/** The think glyph a reasoning row leads with (transcribed from the sample
 * page's `thinkSvg`: 14px box, 1.3 stroke, the same three paths). */
function IconThinkOutline({
  size = 14, className,
}: IconProps): JSX.Element {
  return (
    <svg
      width={size}
      height={size}
      className={className}
      viewBox="0 0 14 14"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-hidden="true"
      strokeWidth={1.3}
    >
      <path d="M7 1.8a3.6 3.6 0 0 1 3.6 3.6c0 1.3-.7 2.2-1.4 2.9-.5.5-.7 1-.7 1.7v.4H5.5v-.4c0-.7-.2-1.2-.7-1.7C4.1 7.6 3.4 6.7 3.4 5.4A3.6 3.6 0 0 1 7 1.8ZM5.5 12h3" stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

/** The reasoning row's leading icon (the sample `thinkSvg`). */
export function IconThinkOutlineRegular(props: IconProps): JSX.Element {
  return <IconThinkOutline {...props} />
}

/** Regular ellipsis (the row menu trigger). */
export function IconEllipsisOutlineRegular(props: IconProps): JSX.Element {
  return <IconEllipsisOutline {...props} strokeWidth={ICON_REGULAR_STROKE} />
}
