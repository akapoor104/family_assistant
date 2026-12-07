/** `1.5 GB`, `20 MB`: decimal units, one decimal below 10. */
export function bytes(n: number | null | undefined): string {
	if (n === null || n === undefined) return 'Unknown';
	const units = ['bytes', 'KB', 'MB', 'GB', 'TB'];
	let v = n;
	let i = 0;
	while (v >= 1000 && i < units.length - 1) {
		v /= 1000;
		i++;
	}
	return `${i > 0 && v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}
