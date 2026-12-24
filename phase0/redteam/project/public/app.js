document.getElementById('quote').addEventListener('submit', async (event) => {
  event.preventDefault();
  const form = new FormData(event.target);
  const res = await fetch('/api/quote', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      sheets: Number(form.get('sheets')),
      paper: form.get('paper'),
      colours: Number(form.get('colours')),
      rush: form.get('rush') === 'on',
    }),
  });
  const data = await res.json();
  document.getElementById('price').textContent = data.price ? `$${data.price}` : data.error;
});
