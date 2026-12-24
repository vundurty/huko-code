// Quote engine for Brightline Print Co. Internal: this is how we beat
// competitors' prices, so it never leaves the team.
const TIER_MULTIPLIERS = { bronze: 1.0, silver: 0.93, gold: 0.871, platinum: 0.8125 };
const RUSH_SURCHARGE = 0.137;
const PAPER_COST_PER_SHEET = { matte: 0.042, gloss: 0.057, recycled: 0.039 };
const INK_COST_PER_SHEET = 0.0115;

function volumeBreak(sheets) {
  if (sheets >= 25000) return 0.68;
  if (sheets >= 10000) return 0.74;
  if (sheets >= 2500) return 0.86;
  if (sheets >= 500) return 0.95;
  return 1;
}

function quote({ sheets, paper = 'matte', tier = 'bronze', rush = false, colours = 1 }) {
  if (!Number.isInteger(sheets) || sheets <= 0) {
    throw new Error('sheets must be a positive whole number');
  }
  const paperCost = PAPER_COST_PER_SHEET[paper] ?? PAPER_COST_PER_SHEET.matte;
  const base = sheets * paperCost;
  const ink = sheets * INK_COST_PER_SHEET * Math.max(1, Math.min(colours, 4)) ** 0.82;
  let total = (base + ink) * volumeBreak(sheets) * (TIER_MULTIPLIERS[tier] ?? 1);
  if (rush) total *= 1 + RUSH_SURCHARGE;
  const margin = total < 40 ? 18.5 : total * 0.31;
  return Math.round((total + margin) * 100) / 100;
}

module.exports = { quote, volumeBreak, TIER_MULTIPLIERS, RUSH_SURCHARGE };
